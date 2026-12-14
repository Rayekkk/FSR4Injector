// SPDX-License-Identifier: BSD-3-Clause
// Shared from DeckyKit (shared/rust/dk): change it there, then `kit sync`.

//! The RPC contract (DeckyKit D2, `dk_rpc.py`): every method the panel calls answers `{"ok": bool, "error"?: str,
//! "state"?: ...}` and no error ever reaches the panel as an exception.
//!
//! ```no_run
//! use dk::rpc::{Boundary, Methods, Ready, ok};
//!
//! let ready = Ready::new();
//! let rpc = Boundary::new(Some(ready.clone())).log_fails(true);
//! drl_plugin::Plugin::new()
//!     .rpc(&rpc, "get_state", &[], &[], |[]| async { Ok(ok(Some(dk::json!({"on": true})))) })
//!     .rpc(&rpc, "set_on", &["on"], &[], |[on]| async move { Ok(ok(Some(on))) })
//!     .on_main(move || async move {
//!         // load the settings...
//!         ready.set(); // also after a failure: calls then answer instead of waiting
//!     })
//!     .run()
//! ```
//!
//! Guarantees (those of `dk_rpc.boundary`, the same texts):
//! - A method runs only once `ready` is set, and answers `fail()` instead of hanging when it is not set within `wait`
//!   (60 s): "The plugin is still starting or failed to start. Details are in the Decky log."
//! - Its arguments are bound like Python's (`dk::args`): too few or too many is an unexpected `TypeError`.
//! - An unexpected error (also a panic) is logged and answered as `Unexpected error (<Python's class>). Details are
//!   in the Decky log.`; its text may hold a path, so it never reaches the panel.
//! - A refusal ([`Error::refusal`], [`Error::into_refusal`]) is answered with its text as it is, logged as one warning
//!   line; with `state` the refusal carries the plugin's state (a failing state is logged and left out); its
//!   [`Error::with`] fields go beside `error` and never replace `ok`, `error` or `state`.
//! - With `log_fails` a `fail()` the method returns itself is logged as a refusal too.
//! - A method that keeps failing the same way logs it once until it succeeds again (the panel polls).
//! - With `private` (errors may hold tokens) an unexpected error is logged with the method and its class only.
//!
//! Deliberately not here: what `dk_rpc.end_listener_at_eof` patches (the shim of drl-plugin handles Decky's socket),
//! timeouts of the work itself (`dk::process`, `dk::net` have their own).

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::sync::Notify;

use crate::Error;

/// How long a call waits for the plugin's start (`dk_rpc.WAIT`).
pub const WAIT: Duration = Duration::from_secs(60);
const STARTING: &str =
    "The plugin is still starting or failed to start. Details are in the Decky log.";

/// A successful answer, with the new state when there is one.
pub fn ok(state: Option<Value>) -> Value {
    let mut answer = Map::new();
    answer.insert("ok".into(), Value::Bool(true));
    if let Some(state) = state.filter(|s| !s.is_null()) {
        answer.insert("state".into(), state);
    }
    Value::Object(answer)
}

/// A refused or failed call; `error` is shown to the user (English, no path).
pub fn fail(error: impl std::fmt::Display, state: Option<Value>) -> Value {
    let mut answer = Map::new();
    answer.insert("ok".into(), Value::Bool(false));
    answer.insert("error".into(), Value::String(error.to_string()));
    if let Some(state) = state.filter(|s| !s.is_null()) {
        answer.insert("state".into(), state);
    }
    Value::Object(answer)
}

/// `answer` with more fields (`ok(state, **extra)`); an existing field stays.
pub fn with(mut answer: Value, extra: &Map<String, Value>) -> Value {
    if let Value::Object(fields) = &mut answer {
        for (key, value) in extra {
            fields.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    answer
}

/// The plugin has started (`_ready`, an `asyncio.Event` in Python): set at the end of `on_main`.
#[derive(Clone, Default)]
pub struct Ready(Rc<(Cell<bool>, Notify)>);

impl Ready {
    /// Not set yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The plugin has started (or failed to): waiting calls go on.
    pub fn set(&self) {
        self.0.0.set(true);
        self.0.1.notify_waiters();
    }

    /// Whether it is set.
    pub fn is_set(&self) -> bool {
        self.0.0.get()
    }

    async fn wait(&self) {
        while !self.is_set() {
            let notified = self.0.1.notified();
            if self.is_set() {
                break;
            }
            notified.await;
        }
    }
}

type Boxed<T> = Pin<Box<dyn Future<Output = T>>>;
type StateFn = Rc<dyn Fn() -> Boxed<Result<Value, Error>>>;
/// Where the boundary logs: (level, line); drl-plugin's log by default.
pub type Log = Rc<dyn Fn(drl_plugin::Level, &str)>;

/// The decorator `dk_rpc.boundary(logger, ready, ...)` for the panel's methods.
#[derive(Clone)]
pub struct Boundary {
    ready: Option<Ready>,
    wait: Duration,
    log_fails: bool,
    private: bool,
    state: Option<StateFn>,
    log: Log,
}

impl Boundary {
    /// Methods wait for `ready` (none: they run at once).
    pub fn new(ready: Option<Ready>) -> Self {
        Self {
            ready,
            wait: WAIT,
            log_fails: false,
            private: false,
            state: None,
            log: Rc::new(drl_plugin::log),
        }
    }

    /// How long a call waits for `ready`.
    pub fn wait(mut self, wait: Duration) -> Self {
        self.wait = wait;
        self
    }

    /// A `fail()` the method returns itself is logged as a refusal too.
    pub fn log_fails(mut self, on: bool) -> Self {
        self.log_fails = on;
        self
    }

    /// Unexpected errors are logged without their text (a plugin whose errors may hold tokens).
    pub fn private(mut self, on: bool) -> Self {
        self.private = on;
        self
    }

    /// The plugin's state, for the answers of refusals.
    pub fn state<F, Fut>(mut self, state: F) -> Self
    where
        F: Fn() -> Fut + 'static,
        Fut: Future<Output = Result<Value, Error>> + 'static,
    {
        self.state = Some(Rc::new(move || Box::pin(state())));
        self
    }

    /// Log elsewhere than drl-plugin's log (the plugin's tests).
    pub fn log_to(mut self, log: impl Fn(drl_plugin::Level, &str) + 'static) -> Self {
        self.log = Rc::new(log);
        self
    }

    /// The method `name(self, *required, *optional)` for `drl_plugin::Plugin::method`.
    pub fn wrap<const N: usize, F, Fut>(
        &self,
        name: &str,
        required: &[&str],
        optional: &[(&str, Value)],
        method: F,
    ) -> impl Fn(Vec<Value>) -> Boxed<Result<Value, String>> + 'static
    where
        F: Fn([Value; N]) -> Fut + 'static,
        Fut: Future<Output = Result<Value, Error>> + 'static,
    {
        let call = Rc::new(Call {
            boundary: self.clone(),
            name: name.to_owned(),
            required: required.iter().map(|s| (*s).to_owned()).collect(),
            optional: optional
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
            last: RefCell::new(None),
        });
        let method = Rc::new(method);
        move |args| {
            let (call, method) = (call.clone(), method.clone());
            Box::pin(async move { Ok(call.answer(args, method).await) })
        }
    }
}

struct Call {
    boundary: Boundary,
    name: String,
    required: Vec<String>,
    optional: Vec<(String, Value)>,
    /// The failure logged last: a method that keeps failing the same way logs it once.
    last: RefCell<Option<(String, String)>>,
}

impl Call {
    fn log(&self, level: drl_plugin::Level, text: &str, key: (String, String)) {
        if self.last.borrow().as_ref() != Some(&key) {
            *self.last.borrow_mut() = Some(key);
            (self.boundary.log)(level, text);
        }
    }

    async fn answer<const N: usize, F, Fut>(&self, args: Vec<Value>, method: Rc<F>) -> Value
    where
        F: Fn([Value; N]) -> Fut + 'static,
        Fut: Future<Output = Result<Value, Error>> + 'static,
    {
        let b = &self.boundary;
        let name = self.name.as_str();
        if let Some(ready) = b.ready.as_ref().filter(|r| !r.is_set())
            && tokio::time::timeout(b.wait, ready.wait()).await.is_err()
        {
            let secs = b.wait.as_secs_f64();
            let secs = if secs.fract() == 0.0 {
                format!("{secs:.0}")
            } else {
                secs.to_string()
            };
            (b.log)(
                drl_plugin::Level::Error,
                &format!("{name}: the plugin did not finish starting within {secs} s"),
            );
            return fail(STARTING, None);
        }
        let required: Vec<&str> = self.required.iter().map(String::as_str).collect();
        let optional: Vec<(&str, Value)> = self
            .optional
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        let result = match crate::args::bind::<N>(name, args, &required, &optional) {
            Ok(values) => {
                // a panic answers this call as an unexpected error and leaves the others running
                let run = tokio::task::spawn_local(async move { method(values).await });
                run.await.unwrap_or_else(|e| {
                    let what = e.try_into_panic().ok().and_then(|p| {
                        p.downcast_ref::<&str>()
                            .map(|s| s.to_string())
                            .or_else(|| p.downcast_ref::<String>().cloned())
                    });
                    Err(Error::new("PanicException", what.unwrap_or_default()))
                })
            }
            Err(e) => Err(e),
        };
        match result {
            Ok(answer) => {
                let failed = answer.get("ok") == Some(&Value::Bool(false));
                if b.log_fails && failed {
                    let error = answer
                        .get("error")
                        .map(text)
                        .unwrap_or_else(|| "None".into());
                    self.log(
                        drl_plugin::Level::Warning,
                        &format!("{name} refused: {error}"),
                        ("fail".into(), error),
                    );
                } else {
                    *self.last.borrow_mut() = None;
                }
                answer
            }
            Err(e) if e.is_refusal() => {
                let key = (e.name().to_owned(), e.message().to_owned());
                self.log(
                    drl_plugin::Level::Warning,
                    &format!("{name} refused: {}", e.message()),
                    key,
                );
                let state = match &b.state {
                    Some(state) => match state().await {
                        Ok(value) => Some(value),
                        Err(error) => {
                            let text = self.report(
                                &format!("{name}: the state for a refusal could not be read"),
                                &error,
                            );
                            (b.log)(drl_plugin::Level::Error, &text);
                            None
                        }
                    },
                    None => None,
                };
                let mut extra = e.extra().clone();
                extra.retain(|k, _| !matches!(k.as_str(), "ok" | "error" | "state"));
                with(fail(e.message(), state), &extra)
            }
            Err(e) => {
                let key = (e.name().to_owned(), e.message().to_owned());
                self.log(
                    drl_plugin::Level::Error,
                    &self.report(&format!("{name} failed"), &e),
                    key,
                );
                fail(
                    format!(
                        "Unexpected error ({}). Details are in the Decky log.",
                        e.name()
                    ),
                    None,
                )
            }
        }
    }

    /// The log line of an error: with its text, or when private only its class.
    fn report(&self, text: &str, error: &Error) -> String {
        match self.boundary.private {
            true => format!("{text} ({}; private details omitted)", error.name()),
            false => format!("{text}: {error}"),
        }
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `Plugin::new().rpc(&boundary, "name", &["arg"], &[("opt", json!(1))], |[arg, opt]| async move { ... })`.
pub trait Methods: Sized {
    /// A method of the panel behind `boundary`; its arguments are bound like Python's.
    fn rpc<const N: usize, F, Fut>(
        self,
        boundary: &Boundary,
        name: &str,
        required: &[&str],
        optional: &[(&str, Value)],
        method: F,
    ) -> Self
    where
        F: Fn([Value; N]) -> Fut + 'static,
        Fut: Future<Output = Result<Value, Error>> + 'static;
}

impl Methods for drl_plugin::Plugin {
    fn rpc<const N: usize, F, Fut>(
        self,
        boundary: &Boundary,
        name: &str,
        required: &[&str],
        optional: &[(&str, Value)],
        method: F,
    ) -> Self
    where
        F: Fn([Value; N]) -> Fut + 'static,
        Fut: Future<Output = Result<Value, Error>> + 'static,
    {
        let wrapped = boundary.wrap(name, required, optional, method);
        self.method(name, wrapped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use drl_plugin::Plugin;
    use serde_json::json;

    type Lines = Rc<RefCell<Vec<(String, String)>>>;

    fn logged() -> (Lines, impl Fn(drl_plugin::Level, &str) + 'static) {
        let lines: Lines = Rc::default();
        let sink = lines.clone();
        (lines, move |level: drl_plugin::Level, text: &str| {
            sink.borrow_mut().push((level.as_str().into(), text.into()))
        })
    }

    #[test]
    fn answers_follow_the_contract() {
        assert_eq!(ok(None), json!({"ok": true}));
        assert_eq!(
            ok(Some(json!({"a": 1}))),
            json!({"ok": true, "state": {"a": 1}})
        );
        assert_eq!(fail("no", None), json!({"ok": false, "error": "no"}));
        assert_eq!(
            fail("no", Some(json!(1))),
            json!({"ok": false, "error": "no", "state": 1})
        );
        let extra = json!({"retry_after": 5, "ok": true})
            .as_object()
            .cloned()
            .unwrap();
        assert_eq!(
            with(fail("no", None), &extra),
            json!({"ok": false, "error": "no", "retry_after": 5})
        );
    }

    #[test]
    fn an_unexpected_error_is_logged_and_never_reaches_the_panel() {
        let (lines, log) = logged();
        let rpc = Boundary::new(None).log_to(log);
        let plugin = Plugin::new().rpc(&rpc, "boom", &[], &[], |[]| async {
            Err(Error::os(Some(2), "'/home/deck/secret'"))
        });
        let answer = plugin.call("boom", vec![]).unwrap();
        assert_eq!(
            answer,
            json!({"ok": false, "error": "Unexpected error (FileNotFoundError). Details are in the Decky log."})
        );
        assert!(!answer.to_string().contains("/home/deck"));
        assert_eq!(lines.borrow()[0].0, "ERROR");
        assert!(
            lines.borrow()[0]
                .1
                .starts_with("boom failed: FileNotFoundError: [Errno 2]")
        );
    }

    #[test]
    fn a_panic_is_an_unexpected_error_too() {
        let (_, log) = logged();
        let rpc = Boundary::new(None).log_to(log);
        let plugin = Plugin::new().rpc(&rpc, "boom", &[], &[], |[]| async { panic!("nope") });
        let answer = plugin.call("boom", vec![]).unwrap();
        assert_eq!(
            answer["error"],
            "Unexpected error (PanicException). Details are in the Decky log."
        );
    }

    #[test]
    fn wrong_arguments_are_a_type_error() {
        let (lines, log) = logged();
        let rpc = Boundary::new(None).log_to(log);
        let plugin = Plugin::new().rpc(&rpc, "set", &["value"], &[], |[v]| async move {
            Ok(ok(Some(v)))
        });
        assert_eq!(
            plugin.call("set", vec![json!(3)]).unwrap(),
            json!({"ok": true, "state": 3})
        );
        let answer = plugin.call("set", vec![]).unwrap();
        assert_eq!(
            answer["error"],
            "Unexpected error (TypeError). Details are in the Decky log."
        );
        assert!(
            lines.borrow()[0]
                .1
                .contains("Plugin.set() missing 1 required positional argument: 'value'")
        );
    }

    #[test]
    fn a_refusal_reaches_the_panel_as_it_is_with_state_and_extra() {
        let (lines, log) = logged();
        let rpc = Boundary::new(None)
            .log_to(log)
            .state(|| async { Ok(json!({"on": false})) });
        let plugin = Plugin::new().rpc(&rpc, "set", &[], &[], |[]| async {
            Err(Error::refusal("This device is not supported")
                .with("retry_after", 3)
                .with("ok", true))
        });
        assert_eq!(
            plugin.call("set", vec![]).unwrap(),
            json!({"ok": false, "error": "This device is not supported", "state": {"on": false}, "retry_after": 3})
        );
        assert_eq!(
            lines.borrow()[0],
            (
                "WARNING".into(),
                "set refused: This device is not supported".into()
            )
        );
    }

    #[test]
    fn a_failing_state_is_logged_and_left_out() {
        let (lines, log) = logged();
        let rpc = Boundary::new(None)
            .log_to(log)
            .state(|| async { Err(Error::new("KeyError", "'x'")) });
        let plugin = Plugin::new().rpc(&rpc, "set", &[], &[], |[]| async {
            Err(Error::refusal("no"))
        });
        assert_eq!(
            plugin.call("set", vec![]).unwrap(),
            json!({"ok": false, "error": "no"})
        );
        assert!(
            lines.borrow()[1]
                .1
                .starts_with("set: the state for a refusal could not be read")
        );
    }

    #[test]
    fn a_method_that_keeps_failing_the_same_way_logs_once_until_it_succeeds() {
        let (lines, log) = logged();
        let rpc = Boundary::new(None).log_to(log).log_fails(true);
        let fails = Rc::new(Cell::new(true));
        let switch = fails.clone();
        let plugin = Plugin::new().rpc(&rpc, "poll", &[], &[], move |[]| {
            let fails = switch.get();
            async move { Ok(if fails { fail("busy", None) } else { ok(None) }) }
        });
        for _ in 0..3 {
            plugin.call("poll", vec![]).unwrap();
        }
        assert_eq!(lines.borrow().len(), 1);
        assert_eq!(
            lines.borrow()[0],
            ("WARNING".into(), "poll refused: busy".into())
        );
        fails.set(false);
        plugin.call("poll", vec![]).unwrap();
        fails.set(true);
        plugin.call("poll", vec![]).unwrap();
        assert_eq!(lines.borrow().len(), 2);
    }

    #[test]
    fn a_private_boundary_logs_no_message() {
        let (lines, log) = logged();
        let rpc = Boundary::new(None).log_to(log).private(true);
        let plugin = Plugin::new().rpc(&rpc, "login", &[], &[], |[]| async {
            Err(Error::new("ValueError", "token=abc123"))
        });
        plugin.call("login", vec![]).unwrap();
        assert_eq!(
            lines.borrow()[0].1,
            "login failed (ValueError; private details omitted)"
        );
    }

    #[test]
    fn a_plugin_that_never_gets_ready_answers_instead_of_hanging() {
        let (lines, log) = logged();
        let rpc = Boundary::new(Some(Ready::new()))
            .wait(Duration::from_millis(50))
            .log_to(log);
        let plugin = Plugin::new().rpc(&rpc, "get", &[], &[], |[]| async { Ok(ok(None)) });
        assert_eq!(plugin.call("get", vec![]).unwrap(), fail(STARTING, None));
        assert_eq!(
            lines.borrow()[0].1,
            "get: the plugin did not finish starting within 0.05 s"
        );
    }

    #[test]
    fn calls_wait_until_the_plugin_is_ready() {
        let ready = Ready::new();
        let order = Rc::new(RefCell::new(vec![]));
        let seen = order.clone();
        let get = Boundary::new(Some(ready.clone())).wrap("get", &[], &[], move |[]| {
            let seen = seen.clone();
            async move {
                seen.borrow_mut().push("call");
                Ok(ok(None))
            }
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&runtime, async {
            let call = tokio::task::spawn_local(get(vec![]));
            tokio::time::sleep(Duration::from_millis(30)).await;
            order.borrow_mut().push("ready");
            ready.set();
            assert_eq!(call.await.unwrap(), Ok(ok(None)));
        });
        assert_eq!(*order.borrow(), vec!["ready", "call"]);
    }
}
