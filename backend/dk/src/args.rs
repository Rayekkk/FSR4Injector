// SPDX-License-Identifier: BSD-3-Clause
// Shared from DeckyKit (shared/rust/dk): change it there, then `kit sync`.

//! A method's arguments as Python binds them to `async def name(self, a, b=1)`: the panel's values by position,
//! defaults for the ones it leaves out, and a `TypeError` with Python's own text for too few or too many.
//!
//! Deliberately not here: checking the values' types (a Python method does not either; each method checks its own
//! input), keyword arguments (the panel sends none).

use serde_json::Value;

use crate::Error;

/// The values for `required` and then `optional` (name, default), in that order.
///
/// ```
/// let [path, value] = dk::args::bind("set", vec![dk::json!("a")], &["path"], &[("value", dk::json!(1))]).unwrap();
/// assert_eq!((path, value), (dk::json!("a"), dk::json!(1)));
/// ```
pub fn bind<const N: usize>(
    method: &str,
    args: Vec<Value>,
    required: &[&str],
    optional: &[(&str, Value)],
) -> Result<[Value; N], Error> {
    assert_eq!(
        N,
        required.len() + optional.len(),
        "{method}: N = required + optional"
    );
    let given = args.len();
    if given < required.len() {
        let missing = &required[given..];
        let names: Vec<String> = missing.iter().map(|name| format!("'{name}'")).collect();
        let list = match names.as_slice() {
            [one] => one.clone(),
            [a, b] => format!("{a} and {b}"),
            [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
            [] => unreachable!(),
        };
        let s = if missing.len() == 1 { "" } else { "s" };
        return Err(type_error(format!(
            "Plugin.{method}() missing {} required positional argument{s}: {list}",
            missing.len()
        )));
    }
    if given > N {
        // Python counts self among the positional arguments
        let (low, high) = (required.len() + 1, N + 1);
        let takes = match low == high {
            true => format!("takes {high} positional argument{}", plural(high)),
            false => format!("takes from {low} to {high} positional arguments"),
        };
        return Err(type_error(format!(
            "Plugin.{method}() {takes} but {} were given",
            given + 1
        )));
    }
    let mut values = args.into_iter();
    let defaults = optional.iter().skip(given.saturating_sub(required.len()));
    let all: Vec<Value> = values
        .by_ref()
        .chain(defaults.map(|(_, value)| value.clone()))
        .collect();
    Ok(all.try_into().expect("counted above"))
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn type_error(message: String) -> Error {
    Error::new("TypeError", message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message<const N: usize>(args: Vec<Value>, req: &[&str], opt: &[(&str, Value)]) -> String {
        bind::<N>("f", args, req, opt)
            .unwrap_err()
            .message()
            .to_owned()
    }

    #[test]
    fn defaults_fill_what_the_panel_leaves_out() {
        let opt = [("b", json!(1)), ("c", json!(null))];
        assert_eq!(
            bind("f", vec![json!(0)], &["a"], &opt).unwrap(),
            [json!(0), json!(1), json!(null)]
        );
        let given = vec![json!(0), json!(5)];
        assert_eq!(
            bind("f", given, &["a"], &opt).unwrap(),
            [json!(0), json!(5), json!(null)]
        );
        assert_eq!(bind::<0>("f", vec![], &[], &[]).unwrap(), [] as [Value; 0]);
    }

    /// The right side is Python 3.14's own text for `Plugin.f(self, ...)` called as `method(self, *args)`.
    #[test]
    fn refusals_read_like_pythons_type_error() {
        assert_eq!(
            message::<1>(vec![], &["a"], &[]),
            "Plugin.f() missing 1 required positional argument: 'a'"
        );
        assert_eq!(
            message::<2>(vec![], &["a", "b"], &[]),
            "Plugin.f() missing 2 required positional arguments: 'a' and 'b'"
        );
        assert_eq!(
            message::<3>(vec![], &["a", "b", "c"], &[]),
            "Plugin.f() missing 3 required positional arguments: 'a', 'b', and 'c'"
        );
        assert_eq!(
            message::<0>(vec![json!(1)], &[], &[]),
            "Plugin.f() takes 1 positional argument but 2 were given"
        );
        assert_eq!(
            message::<1>(vec![json!(1), json!(2)], &["a"], &[]),
            "Plugin.f() takes 2 positional arguments but 3 were given"
        );
        assert_eq!(
            message::<2>(
                vec![json!(1), json!(2), json!(3)],
                &["a"],
                &[("b", json!(0))]
            ),
            "Plugin.f() takes from 2 to 3 positional arguments but 4 were given"
        );
        let e = bind::<1>("f", vec![], &["a"], &[]).unwrap_err();
        assert_eq!((e.name(), e.is_refusal()), ("TypeError", false));
    }
}
