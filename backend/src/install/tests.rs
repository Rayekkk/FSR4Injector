// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//! Launch options and verdicts against what 1.4.0 computes (golden.rs), and the rules of game folders: only
//! files we wrote, removed only while their SHA matches, never through a link.

use super::*;
use crate::golden;
use crate::service::tests::TempDir;
use proptest::{collection::vec, prelude::*};
use serde_json::{Map, json};

/// Where 2.0.0 parts from 1.4.0 on purpose: single quotes stay single; an unclosed quote, a control character or a
/// non-ASCII space, and %command% inside another word are refused (None) or, on removal, left as they are (1.4.0
/// split them into other shell syntax); options without %command% are the game's arguments (Steam appends them), so
/// they stay after ours; with two WINEDLLOVERRIDES the last one, which the shell keeps, gets our entry; an overrides
/// value with a shell operator outside quotes (`;` ends the assignment) is refused.
const NOT_AS_1_4: &[(&str, bool, Option<&str>)] = &[
    (
        "WINEDLLOVERRIDES=;;amdxc64=n,b;;dxgi=n;; %command%",
        false,
        None,
    ),
    (
        "WINEDLLOVERRIDES=;;amdxc64=n,b;;dxgi=n;; %command%",
        true,
        None,
    ),
    (
        "WINEDLLOVERRIDES='version=n,b' %command%",
        false,
        Some("WINEDLLOVERRIDES='version=n,b;amdxc64=n,b' %command%"),
    ),
    (
        "WINEDLLOVERRIDES='version=n,b' %command%",
        true,
        Some("WINEDLLOVERRIDES='version=n,b;amdxc64=n,b' FSR_WATERMARK=1 %command%"),
    ),
    ("WINEDLLOVERRIDES=\" %command%", false, None),
    ("WINEDLLOVERRIDES=\" %command%", true, None),
    ("WINEDLLOVERRIDES=\"x\"y\" %command%", false, None),
    ("WINEDLLOVERRIDES=\"x\"y\" %command%", true, None),
    ("a\u{1c}b %command%", false, None),
    ("a\u{1c}b %command%", true, None),
    ("żółw\u{a0}%command% ąę", false, None),
    ("żółw\u{a0}%command% ąę", true, None),
    ("%command%%command%", false, None),
    ("%command%%command%", true, None),
    (
        "WINEDLLOVERRIDES=AMDXC64=n,b",
        false,
        Some("WINEDLLOVERRIDES=amdxc64=n,b %command% WINEDLLOVERRIDES=AMDXC64=n,b"),
    ),
    (
        "WINEDLLOVERRIDES=AMDXC64=n,b",
        true,
        Some("WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command% WINEDLLOVERRIDES=AMDXC64=n,b"),
    ),
    (
        "WINEDLLOVERRIDES=amdxc64=b",
        false,
        Some("WINEDLLOVERRIDES=amdxc64=n,b %command% WINEDLLOVERRIDES=amdxc64=b"),
    ),
    (
        "WINEDLLOVERRIDES=amdxc64=b",
        true,
        Some("WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command% WINEDLLOVERRIDES=amdxc64=b"),
    ),
    (
        "WINEDLLOVERRIDES==",
        false,
        Some("WINEDLLOVERRIDES=amdxc64=n,b %command% WINEDLLOVERRIDES=="),
    ),
    (
        "WINEDLLOVERRIDES==",
        true,
        Some("WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command% WINEDLLOVERRIDES=="),
    ),
    (
        "%COMMAND% WINEDLLOVERRIDES=,,=n,b",
        false,
        Some("WINEDLLOVERRIDES=amdxc64=n,b %command% %COMMAND% WINEDLLOVERRIDES=,,=n,b"),
    ),
    (
        "%COMMAND% WINEDLLOVERRIDES=,,=n,b",
        true,
        Some(
            "WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command% %COMMAND% WINEDLLOVERRIDES=,,=n,b",
        ),
    ),
    (
        "WINEDLLOVERRIDES=dxgi=n WINEDLLOVERRIDES=d3d11=n %command%",
        false,
        Some("WINEDLLOVERRIDES=dxgi=n WINEDLLOVERRIDES=\"d3d11=n;amdxc64=n,b\" %command%"),
    ),
    (
        "WINEDLLOVERRIDES=dxgi=n WINEDLLOVERRIDES=d3d11=n %command%",
        true,
        Some(
            "WINEDLLOVERRIDES=dxgi=n WINEDLLOVERRIDES=\"d3d11=n;amdxc64=n,b\" FSR_WATERMARK=1 %command%",
        ),
    ),
];

/// has_token where 2.0.0 parts from 1.4.0: without %command% the token is the game's argument, not Wine's.
const HAS_TOKEN_NOT_AS_1_4: &[(&str, bool)] = &[
    ("WINEDLLOVERRIDES=AMDXC64=n,b", false),
    ("WINEDLLOVERRIDES=;;amdxc64=n,b;;dxgi=n;; %command%", false),
];

/// (current, original, without_token) turned off after an edit, where 2.0.0 parts from 1.4.0: an overrides word with
/// nothing of ours stays as typed, arguments the user removed stay removed.
const WITHOUT_TOKEN_NOT_AS_1_4: &[(&str, &str, &str)] = &[
    (
        "WINEDLLOVERRIDES='version=n,b' %command%",
        "WINEDLLOVERRIDES=version=n,b %command%",
        "WINEDLLOVERRIDES='version=n,b' %command%",
    ),
    (
        "WINEDLLOVERRIDES= %command%",
        "%command%",
        "WINEDLLOVERRIDES= %command%",
    ),
    ("%command%", "-dx12", ""),
    ("%command%", "%COMMAND%", ""),
    // a shell operator outside quotes in the overrides: left as it is
    (
        "WINEDLLOVERRIDES=;;amdxc64=n,b;;dxgi=n;; %command%",
        "WINEDLLOVERRIDES=dxgi=n %command%",
        "WINEDLLOVERRIDES=;;amdxc64=n,b;;dxgi=n;; %command%",
    ),
];

#[test]
fn launch_options_match_1_4() {
    for (options, watermark, want) in golden::WITH_TOKEN {
        let got = with_token(options, *watermark).ok();
        let different = NOT_AS_1_4
            .iter()
            .find(|(o, w, _)| o == options && w == watermark);
        let want = different.map_or(Some(*want), |d| d.2);
        assert_eq!(got.as_deref(), want, "{options:?} {watermark}");
    }
    for (options, want) in golden::HAS_TOKEN {
        let different = HAS_TOKEN_NOT_AS_1_4.iter().find(|(o, _)| o == options);
        let want = different.map_or(*want, |d| d.1);
        assert_eq!(has_token(options), want, "{options:?}");
    }
    for (current, original, applied, want) in golden::WITHOUT_TOKEN {
        let got = without_token(current, original, applied);
        let different = WITHOUT_TOKEN_NOT_AS_1_4
            .iter()
            .find(|(c, o, _)| c == current && o == original);
        // options that cannot be changed safely, edited since: left as they are
        let want = match (parse(current), different) {
            (Err(_), _) if strip(current) != *applied => strip(current),
            (_, Some((_, _, want))) => want,
            _ => want,
        };
        assert_eq!(got, want, "{current:?} {original:?} {applied:?}");
    }
}

#[test]
fn quoted_launch_options_keep_their_shell_meaning() {
    let refused = |options: &str| {
        let e = with_token(options, false).unwrap_err();
        assert_eq!((e.is_refusal(), e.message()), (true, UNSAFE_OPTIONS));
    };
    for (options, want) in [
        // a value with a space in double quotes: ours goes inside, the user's text stays
        (
            r#"WINEDLLOVERRIDES="dxgi=n,b; d3d11=n,b" %command%"#,
            r#"WINEDLLOVERRIDES="dxgi=n,b; d3d11=n,b;amdxc64=n,b" %command%"#,
        ),
        (
            "WINEDLLOVERRIDES='dxgi=n,b; d3d11=n,b' %command%",
            "WINEDLLOVERRIDES='dxgi=n,b; d3d11=n,b;amdxc64=n,b' %command%",
        ),
        (
            r#"WINEDLLOVERRIDES="dxgi=n,b;" %command%"#,
            r#"WINEDLLOVERRIDES="dxgi=n,b;amdxc64=n,b" %command%"#,
        ),
        (
            "WINEDLLOVERRIDES=dxgi=n,b %command%",
            r#"WINEDLLOVERRIDES="dxgi=n,b;amdxc64=n,b" %command%"#,
        ),
        // other variables before and after, quoted values with spaces kept as typed
        (
            r#"MANGOHUD_CONFIG="fps_limit=60, gpu_temp" WINEDLLOVERRIDES="winmm=n,b; dinput8=n,b" PROTON_LOG=1 %command% -x"#,
            r#"MANGOHUD_CONFIG="fps_limit=60, gpu_temp" WINEDLLOVERRIDES="winmm=n,b; dinput8=n,b;amdxc64=n,b" PROTON_LOG=1 %command% -x"#,
        ),
        (
            r#"PROTON_ENV='a  b' %command% --name "My  Save""#,
            r#"WINEDLLOVERRIDES=amdxc64=n,b PROTON_ENV='a  b' %command% --name "My  Save""#,
        ),
        // %command% elsewhere, or none (the options were the game's arguments): overrides after it are the game's
        (
            r#"gamemoderun %command% WINEDLLOVERRIDES="a=n; b=n""#,
            r#"WINEDLLOVERRIDES=amdxc64=n,b gamemoderun %command% WINEDLLOVERRIDES="a=n; b=n""#,
        ),
        (
            r#"WINEDLLOVERRIDES="a=n; b=n""#,
            r#"WINEDLLOVERRIDES=amdxc64=n,b %command% WINEDLLOVERRIDES="a=n; b=n""#,
        ),
        (
            r#"-name "two words""#,
            r#"WINEDLLOVERRIDES=amdxc64=n,b %command% -name "two words""#,
        ),
        // our entry already there, alone or in a list sharing its mode: once, at the end
        (
            r#"WINEDLLOVERRIDES="amdxc64=n,b; dxgi=n,b" %command%"#,
            r#"WINEDLLOVERRIDES=" dxgi=n,b;amdxc64=n,b" %command%"#,
        ),
        (
            r#"WINEDLLOVERRIDES="dxgi,amdxc64=n,b; d3d11=n" %command%"#,
            r#"WINEDLLOVERRIDES="dxgi=n,b; d3d11=n;amdxc64=n,b" %command%"#,
        ),
        // escapes and `;` outside the overrides are the user's; after a `;` ours goes where the game's command starts
        (
            r#"echo a\ b; %command%"#,
            r#"echo a\ b; WINEDLLOVERRIDES=amdxc64=n,b %command%"#,
        ),
    ] {
        let got = with_token(options, false).unwrap();
        assert_eq!(got, want, "{options}");
        assert!(has_token(&got), "{got}");
        assert!(
            !has_token(options) || options.contains("amdxc64"),
            "{options}"
        );
    }
    assert_eq!(
        with_token(r#"WINEDLLOVERRIDES="dxgi=n,b; d3d11=n,b" %command%"#, true).unwrap(),
        r#"WINEDLLOVERRIDES="dxgi=n,b; d3d11=n,b;amdxc64=n,b" FSR_WATERMARK=1 %command%"#
    );
    // unclosed quotes, a trailing backslash, a value mixing quotes or escaping: refused, and never ours
    for options in [
        r#"WINEDLLOVERRIDES="dxgi=n,b; d3d11=n,b %command%"#,
        "WINEDLLOVERRIDES='dxgi=n,b %command%",
        r#"%command% -name "x"#,
        r"%command% \",
        r#"WINEDLLOVERRIDES=dxgi"=n;"b %command%"#,
        r#"WINEDLLOVERRIDES="a\"b" %command%"#,
        r"WINEDLLOVERRIDES=a\;b %command%",
        r#"WINEDLLOVERRIDES="dxgi=n"ą %command%"#,
    ] {
        refused(options);
        assert!(!has_token(options), "{options}");
    }
}

#[test]
fn only_overrides_before_command_count() {
    // after %command% it is the game's argument: left alone, ours goes in front, and it never counts as ours
    let options = r#"gamemoderun %command% WINEDLLOVERRIDES="dxgi=n,b""#;
    assert_eq!(
        with_token(options, true).unwrap(),
        r#"WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 gamemoderun %command% WINEDLLOVERRIDES="dxgi=n,b""#
    );
    for options in [
        "%command% WINEDLLOVERRIDES=amdxc64=n,b",
        "gamemoderun %command% WINEDLLOVERRIDES=\"dxgi=n,b;amdxc64=n,b\"",
        // no %command%: Steam passes it all to the game
        "WINEDLLOVERRIDES=amdxc64=n,b",
        "-dx12 WINEDLLOVERRIDES=amdxc64=n,b",
    ] {
        assert!(!has_token(options), "{options}");
        let (verdict, _) = session_verdict(None, 1.0, Some(options), true);
        assert_eq!(verdict, "failed", "{options}");
    }
    let (verdict, _) = session_verdict(
        None,
        1.0,
        Some("WINEDLLOVERRIDES=amdxc64=n,b %command%"),
        true,
    );
    assert_eq!(verdict, "missed");
    // turning off takes ours out before %command% only
    let back = without_token(
        "WINEDLLOVERRIDES=amdxc64=n,b %command% WINEDLLOVERRIDES=amdxc64=n,b -x",
        "%command% WINEDLLOVERRIDES=amdxc64=n,b",
        "y",
    );
    assert_eq!(back, "%command% WINEDLLOVERRIDES=amdxc64=n,b -x");
}

#[test]
fn the_last_overrides_assignment_is_the_one_the_game_gets() {
    let options = r#"WINEDLLOVERRIDES=dxgi=n,b WINEDLLOVERRIDES="d3dcompiler_47=n" %command%"#;
    let got = with_token(options, false).unwrap();
    assert_eq!(
        got,
        r#"WINEDLLOVERRIDES=dxgi=n,b WINEDLLOVERRIDES="d3dcompiler_47=n;amdxc64=n,b" %command%"#
    );
    assert!(has_token(&got));
    // ours in the first one only (1.4.0 put it there): the shell keeps the second
    assert!(!has_token(
        r#"WINEDLLOVERRIDES="dxgi=n,b;amdxc64=n,b" WINEDLLOVERRIDES="d3dcompiler_47=n" %command%"#
    ));
    // the variable unset or set some other way before %command%: cannot be changed safely, never ours
    for options in [
        "env -u WINEDLLOVERRIDES %command%",
        "env --unset=WINEDLLOVERRIDES %command%",
        "unset WINEDLLOVERRIDES; %command%",
        r#"env "WINEDLLOVERRIDES=dxgi=n" %command%"#,
    ] {
        assert_eq!(
            with_token(options, false).unwrap_err().message(),
            UNSAFE_OPTIONS,
            "{options}"
        );
        let ours = format!("WINEDLLOVERRIDES=amdxc64=n,b {options}");
        assert!(!has_token(&ours), "{ours}");
    }
    // after %command% the name is the game's business
    assert_eq!(
        with_token("%command% -u WINEDLLOVERRIDES", false).unwrap(),
        "WINEDLLOVERRIDES=amdxc64=n,b %command% -u WINEDLLOVERRIDES"
    );
}

#[test]
fn command_inside_another_word_or_twice_is_refused() {
    for options in [
        "sh -c 'DXVK_ASYNC=1 %command%'",
        r#"eval "%command%""#,
        "WINEDLLOVERRIDES=dxgi=n,b sh -c '%command% -x'",
        "%command% ; %command%",
        "x%command%",
    ] {
        assert_eq!(
            with_token(options, false).unwrap_err().message(),
            UNSAFE_OPTIONS,
            "{options}"
        );
        assert!(!has_token(options), "{options}");
    }
}

#[test]
fn options_without_command_stay_the_games_arguments() {
    for (options, want) in [
        (
            "-dx12 WINEDLLOVERRIDES=dxgi=n,b",
            "WINEDLLOVERRIDES=amdxc64=n,b %command% -dx12 WINEDLLOVERRIDES=dxgi=n,b",
        ),
        ("", "WINEDLLOVERRIDES=amdxc64=n,b %command%"),
        ("  -x  ", "WINEDLLOVERRIDES=amdxc64=n,b %command% -x"),
    ] {
        let applied = with_token(options, false).unwrap();
        assert_eq!(applied, want, "{options}");
        assert!(has_token(&applied));
        // untouched since: the original back
        let back = without_token(&applied, options, &applied);
        assert_eq!(back, options);
    }
}

#[test]
fn words_are_split_as_the_shell_splits_them() {
    assert_eq!(strip("\x1f a\u{a0}b \n"), "a\u{a0}b");
    // a tab is a blank; quoted newlines and other spaces are part of the word
    assert_eq!(
        with_token("A=1\t%command%", false).unwrap(),
        "WINEDLLOVERRIDES=amdxc64=n,b A=1 %command%"
    );
    assert_eq!(
        with_token("%command% -name \"Foo\u{a0}Bar\n2\"", false).unwrap(),
        "WINEDLLOVERRIDES=amdxc64=n,b %command% -name \"Foo\u{a0}Bar\n2\""
    );
    // a newline ends the shell command; other controls and non-ASCII spaces outside quotes are not blanks to sh
    for options in [
        "export DXVK_HUD=1\n%command%",
        "%command% -name Foo\u{a0}Bar",
        "%command%\u{3000}-x",
        "A=1\r %command%",
        "a\u{1c}b %command%",
    ] {
        assert_eq!(
            with_token(options, false).unwrap_err().message(),
            UNSAFE_OPTIONS,
            "{options:?}"
        );
        assert!(
            !has_token(&format!("WINEDLLOVERRIDES=amdxc64=n,b {options}")),
            "{options:?}"
        );
    }
    // at either end they are only the end of the line
    assert_eq!(
        with_token("\n %command% -x\n", false).unwrap(),
        "WINEDLLOVERRIDES=amdxc64=n,b %command% -x"
    );
}

#[test]
fn turning_on_and_off_gives_back_the_users_exact_text() {
    for options in [
        r#"WINEDLLOVERRIDES="dxgi=n,b" %command%"#,
        r#"WINEDLLOVERRIDES="dxgi=n,b;"  %command%  -x"#,
        "WINEDLLOVERRIDES=amdxc64=b %command%",
        "-name 'two  words'\t-x",
        "WINEDLLOVERRIDES= %command%",
    ] {
        let mut s = setup();
        let applied = enable_in(&mut s, options, true).unwrap();
        assert_eq!(s.manifest.entries[&70].launch_original, options);
        let result = disable(&mut s.manifest, 70, &applied);
        assert_eq!(result.launch_options, options);
    }
    // our token left by an earlier install is never the user's
    let mut s = setup();
    enable_in(&mut s, "WINEDLLOVERRIDES=amdxc64=n,b  %command% -x", true).unwrap();
    assert_eq!(s.manifest.entries[&70].launch_original, "%command% -x");
}

#[test]
fn taking_ours_out_restores_the_users_text() {
    for original in [
        r#"WINEDLLOVERRIDES="dxgi=n,b; d3d11=n,b" %command%"#,
        "WINEDLLOVERRIDES='dxgi=n,b; d3d11=n,b' PROTON_LOG=1 %command% -x",
        r#"A="1 2" WINEDLLOVERRIDES="dxgi=n,b;d3d12=n" %command% --name "My  Save""#,
        "WINEDLLOVERRIDES=dxgi=n,b %command%",
        r#"-name "two words""#,
    ] {
        let applied = with_token(original, false).unwrap();
        // untouched since: the original as it was
        let back = without_token(&applied, original, &applied);
        assert_eq!(back, original);
        // edited since (a word added at the end): only ours goes
        let edited = format!("{applied} -extra");
        let back = without_token(&edited, original, &applied);
        let want = match original.contains("%command%") {
            true => format!("{original} -extra"),
            false => format!("%command% {original} -extra"),
        };
        assert_eq!(back, want, "{original}");
    }
    // only our entry in the user's list: the rest, quotes and spaces as they were
    let back = without_token(
        r#"WINEDLLOVERRIDES="dxgi=n,b; amdxc64=n,b; d3d11=n" %command%"#,
        "",
        "x",
    );
    assert_eq!(back, r#"WINEDLLOVERRIDES="dxgi=n,b; d3d11=n" %command%"#);
    // edited since, the user's own overrides word that ours filled or took amdxc64 from: it comes back
    for (original, want) in [
        (
            "WINEDLLOVERRIDES=dxgi=n,b gamescope -- env WINEDLLOVERRIDES= %command%",
            "WINEDLLOVERRIDES=dxgi=n,b gamescope -- env WINEDLLOVERRIDES= %command% -x",
        ),
        (
            r#"WINEDLLOVERRIDES="amdxc64=b" %command%"#,
            "WINEDLLOVERRIDES=amdxc64=b %command% -x",
        ),
        (
            r#"WINEDLLOVERRIDES="dxgi=n;amdxc64=b" %command%"#,
            r#"WINEDLLOVERRIDES="dxgi=n;amdxc64=b" %command% -x"#,
        ),
    ] {
        let applied = with_token(original, false).unwrap();
        let back = without_token(&format!("{applied} -x"), original, &applied);
        assert_eq!(back, want, "{original}");
    }
    // options that cannot be read safely stay as they are
    let broken = r#"WINEDLLOVERRIDES="dxgi=n,b;amdxc64=n,b %command%"#;
    let back = without_token(broken, "-x", "y");
    assert_eq!(back, broken);
}

#[test]
fn arguments_removed_while_on_stay_removed() {
    for original in ["-dx12", "-dx12 -novid", ""] {
        for watermark in [false, true] {
            let mut s = setup();
            let applied = enable_in(&mut s, original, true).unwrap();
            let edited = applied.strip_suffix(original).unwrap().trim_end();
            let back = restored_options(&s.manifest.entries[&70], edited);
            assert_eq!(back, "", "{original}");
            // Repair or the watermark switch in between record the edit as the user's
            let now = match watermark {
                true => set_watermark(&mut s.manifest, 70, edited, true)
                    .unwrap()
                    .unwrap(),
                false => enable_in(&mut s, edited, true).unwrap(),
            };
            assert_eq!(s.manifest.entries[&70].launch_original, "", "{original}");
            let result = disable(&mut s.manifest, 70, &now);
            assert_eq!(result.launch_options, "", "{original} {watermark}");
        }
    }
}

#[test]
fn a_missed_session_names_decky_launch_options_only_when_it_starts_the_game() {
    let reason = |options| session_verdict(None, 1.0, Some(options), true);
    let (verdict, with) = reason("WINEDLLOVERRIDES=amdxc64=n,b ~/.dlo/run %command%");
    assert_eq!(verdict, "missed");
    assert!(with.ends_with(
        "all games. If an option in Decky Launch Options sets WINEDLLOVERRIDES for this game, it \
        replaced the plugin's: turn on FSR4 Injector for the game there too."
    ));
    let (verdict, without) = reason("WINEDLLOVERRIDES=amdxc64=n,b %command%");
    assert_eq!(verdict, "missed");
    assert!(without.ends_with("reinstalled, press Repair FSR4 in all games."));
}

#[test]
fn a_lost_launch_option_names_decky_launch_options_only_when_it_starts_the_game() {
    let reason = |options, managed| {
        let (verdict, reason) = session_verdict(None, 1.0, Some(options), managed);
        assert_eq!(verdict, "failed");
        reason
    };
    let (dlo, plain) = ("~/.dlo/run %command%", "%command%");
    assert_eq!(
        reason(dlo, false),
        "FSR4 Injector was not loaded. The game starts through Decky Launch Options: check that FSR4 Injector is on \
        for this game there. If it is and the game was updated or reinstalled, press Repair FSR4 in all games."
    );
    assert!(
        reason(plain, false).contains("add WINEDLLOVERRIDES=amdxc64=n,b in front of %command%")
    );
    assert!(reason(dlo, true).ends_with(
        "With Add launch option automatically on, turn the game off and on again, or turn on FSR4 Injector for it in \
        Decky Launch Options."
    ));
    assert!(
        reason(plain, true)
            .ends_with("With Add launch option automatically on, turn the game off and on again.")
    );
}

/// 1.4.0's reason with what 2.0.0 says differently.
fn reworded(reason: &str) -> String {
    let mut reason = reason.replace("ran in the last session.", "ran when FSR was last used.");
    reason = reason.replace(
        "Toggle the game off and on to repair.",
        "With Add launch option automatically on, turn the game off and on again.",
    );
    if reason.ends_with("graphics settings.") {
        reason += " If it is already chosen, try Proton 11 or Proton Experimental.";
    }
    if reason.ends_with("in its launcher).") {
        reason += " If the game was updated or reinstalled, press Repair FSR4 in all games.";
    }
    reason
}

#[test]
fn verdicts_match_1_4() {
    for (text, verdict_want, reason) in golden::VERDICTS {
        let s = Status::read((*text).to_owned());
        assert_eq!(
            verdict(s.as_ref()),
            (*verdict_want, reworded(reason)),
            "{text}"
        );
    }
    for (text, start, options, managed, verdict_want, reason, running) in golden::SESSIONS {
        let s = Status::read((*text).to_owned());
        // 1.4.0 counted a token without %command% (the game's argument then); 2.0.0 needs %command%, tested below
        let options = match options.contains("%command%") {
            true => options.to_string(),
            false => format!("{options} %command%"),
        };
        let got = session_verdict(s.as_ref(), *start, Some(&options), *managed);
        assert_eq!(
            got,
            (*verdict_want, reworded(reason)),
            "{text} {start} {options}"
        );
        let model = running_model(s.as_ref(), Some(*start)).unwrap_or_default();
        assert_eq!(model, *running, "{text} {start}");
    }
    assert_eq!(running_model(None, None), None);
}

/// A game folder, the plugin's files and an empty manifest in a fresh folder.
struct Setup {
    dir: crate::service::tests::TempDir,
    manifest: Manifest,
    shim: PathBuf,
    ffx: PathBuf,
    game: PathBuf,
}

fn setup() -> Setup {
    let dir = crate::service::tests::TempDir::new();
    let game = dir.join("game");
    std::fs::create_dir_all(&game).unwrap();
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let (shim, ffx) = (dir.join("shim.dll"), dir.join("data/amdxcffx64.dll"));
    std::fs::write(&shim, "shim v1").unwrap();
    std::fs::write(&ffx, "amd library").unwrap();
    let manifest = Manifest::open(dir.join("settings/manifest.json"));
    Setup {
        dir,
        manifest,
        shim,
        ffx,
        game,
    }
}

impl Setup {
    fn sources(&self) -> Sources {
        Sources {
            shim: self.shim.clone(),
            ffx: self.ffx.clone(),
            gpu: Gpu::new(5390, 150, 20),
        }
    }

    /// The list as it is on disk.
    fn saved(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.dir.join("settings/manifest.json")).unwrap())
            .unwrap()
    }
}

fn enable_in(s: &mut Setup, options: &str, launch: bool) -> Result<String, Error> {
    enable_as(s, 70, options, launch)
}

fn enable_as(s: &mut Setup, appid: u64, options: &str, launch: bool) -> Result<String, Error> {
    let (sources, target) = (s.sources(), s.game.to_str().unwrap());
    enable(
        &mut s.manifest,
        appid,
        target,
        &sources,
        options,
        launch,
        false,
    )
}

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
#[cfg(unix)]
fn a_game_in_a_folder_whose_name_is_not_utf8_goes_on_and_off() {
    use std::os::unix::ffi::OsStrExt;
    let mut s = setup();
    let folder = s.dir.0.join(std::ffi::OsStr::from_bytes(b"Caf\xe9"));
    std::fs::create_dir_all(&folder).unwrap();
    s.game = PathBuf::from(paths::text(&folder));
    enable_in(&mut s, "", true).unwrap();
    assert_eq!(listing(&folder), [SHIM, FFX, GPU]);
    std::fs::write(folder.join(STATUS), r#"{"dll_loaded": true}"#).unwrap();
    // the list as the next start reads it
    let mut again = Manifest::open(s.dir.join("settings/manifest.json"));
    assert_eq!(again.problem, "");
    assert!(read_status(&again.entries[&70]).is_some());
    std::fs::write(&s.shim, "shim v2").unwrap();
    assert_eq!(refresh_shim(&mut again, &s.shim), 1);
    assert_eq!(std::fs::read(folder.join(SHIM)).unwrap(), b"shim v2");
    disable(&mut again, 70, "");
    assert_eq!(listing(&folder), [] as [&str; 0]);
    assert!(again.entries.is_empty() && !s.game.exists());
}

#[test]
fn enable_then_disable_restores_the_folder_and_the_options() {
    let mut s = setup();
    std::fs::write(s.game.join("game.exe"), "x").unwrap();
    let options = enable_in(&mut s, "-dx12", true).unwrap();
    assert_eq!(options, "WINEDLLOVERRIDES=amdxc64=n,b %command% -dx12");
    assert_eq!(
        listing(&s.game),
        [
            "amdxc64.dll",
            "amdxcffx64.dll",
            "fsr4injector.gpu",
            "game.exe"
        ]
    );
    assert_eq!(
        std::fs::read_to_string(s.game.join(GPU)).unwrap(),
        "5390 150 20\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (a, b) = (
            std::fs::metadata(&s.ffx).unwrap(),
            std::fs::metadata(s.game.join(FFX)).unwrap(),
        );
        assert_eq!(a.ino(), b.ino(), "one hard-linked copy of AMD's library");
    }
    let saved = s.saved();
    let entry = &saved["70"];
    assert_eq!(entry["launch_original"], "-dx12");
    assert_eq!(entry["mode"], "native");
    assert_eq!(entry["files"].as_object().unwrap().len(), 3);
    let keys: Vec<&String> = entry.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "target_dir",
            "files",
            "launch_original",
            "mode",
            "launch_applied",
            "enabled_at"
        ]
    );
    // the shim leaves its status; a status file goes with the rest
    std::fs::write(s.game.join(STATUS), "{}").unwrap();
    let result = disable(&mut s.manifest, 70, &options);
    assert_eq!(result.launch_options, "-dx12");
    assert!(result.kept.is_empty());
    assert_eq!(listing(&s.game), ["game.exe"]);
    assert!(s.manifest.entries.is_empty());
    // a game not set up: the options as they are
    let result = disable(&mut s.manifest, 71, "  a  ");
    assert_eq!(result.launch_options, "  a  ");
}

#[test]
fn a_foreign_file_stops_the_install_and_a_changed_one_stays() {
    let mut s = setup();
    std::fs::write(s.game.join(SHIM), "someone else's").unwrap();
    let e = enable_in(&mut s, "", true).unwrap_err();
    assert_eq!(
        (e.is_refusal(), e.message()),
        (
            true,
            "amdxc64.dll already exists in the game folder and is not ours; leaving it alone"
        )
    );
    assert!(s.manifest.entries.is_empty());
    std::fs::remove_file(s.game.join(SHIM)).unwrap();
    enable_in(&mut s, "", false).unwrap();
    std::fs::write(s.game.join(SHIM), "edited by the user").unwrap();
    let result = disable(&mut s.manifest, 70, " x ");
    assert_eq!(result.kept, ["amdxc64.dll"]);
    assert_eq!(
        result.launch_options, " x ",
        "hands-off: the options as the panel sent them"
    );
    assert_eq!(listing(&s.game), ["amdxc64.dll"]);
}

#[test]
fn a_file_that_cannot_be_read_stops_the_install_before_any_change() {
    let refused = |s: &mut Setup, name: &str| {
        let (files, entries) = (listing(&s.game), s.manifest.entries.clone());
        let list = s.dir.join("settings/manifest.json");
        let saved = std::fs::read(&list).ok();
        let e = enable_in(s, "-x", true).unwrap_err();
        assert!(e.is_refusal(), "{name}: {e}");
        let start = format!("could not read {name} in the game folder (");
        assert!(e.message().starts_with(&start), "{e}");
        assert!(!e.message().contains(s.game.to_str().unwrap()), "{e}");
        assert_eq!(listing(&s.game), files);
        assert_eq!(s.manifest.entries, entries);
        assert_eq!(std::fs::read(&list).ok(), saved);
        e.message()[start.len()..].to_owned()
    };
    for name in [SHIM, FFX, GPU] {
        // a folder of that name: unreadable for every user, root too
        let mut s = setup();
        std::fs::create_dir(s.game.join(name)).unwrap();
        let reason = refused(&mut s, name);
        if cfg!(unix) {
            assert_eq!(reason, format!("{name} is not a regular file)"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // a game that is on (Repair), its file without read permission
            let mut s = setup();
            enable_in(&mut s, "", true).unwrap();
            let file = s.game.join(name);
            std::fs::remove_file(&file).unwrap(); // not through AMD's hard link
            std::fs::write(&file, "unreadable").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::File::open(&file).is_err() {
                // root ignores the file's mode
                assert_eq!(refused(&mut s, name), "Permission denied)");
            }
        }
    }
}

#[test]
fn a_plugin_update_refreshes_only_our_own_shim() {
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    std::fs::write(&s.shim, "shim v2").unwrap();
    assert_eq!(refresh_shim(&mut s.manifest, &s.shim), 1);
    assert_eq!(
        std::fs::read_to_string(s.game.join(SHIM)).unwrap(),
        "shim v2"
    );
    assert_eq!(refresh_shim(&mut s.manifest, &s.shim), 0);
    let ours = s.manifest.entries[&70].files.clone();
    std::fs::write(s.game.join(SHIM), "the user's").unwrap();
    std::fs::write(&s.shim, "shim v3").unwrap();
    assert_eq!(refresh_shim(&mut s.manifest, &s.shim), 0);
    assert_eq!(
        s.manifest.entries[&70].files, ours,
        "the list names only the build we put there"
    );
    assert_eq!(
        std::fs::read_to_string(s.game.join(SHIM)).unwrap(),
        "the user's"
    );
    // Repair replaces our older build too
    std::fs::write(s.game.join(SHIM), "shim v2").unwrap();
    enable_in(&mut s, "", true).unwrap();
    assert_eq!(
        std::fs::read_to_string(s.game.join(SHIM)).unwrap(),
        "shim v3"
    );
    disable(&mut s.manifest, 70, "");
    assert!(listing(&s.game).is_empty());
}

#[test]
#[cfg(unix)]
fn a_link_in_the_game_folder_is_never_written_through() {
    let mut s = setup();
    let outside = s.dir.join("outside.dll");
    std::fs::write(&outside, "keep").unwrap();
    std::os::unix::fs::symlink(&outside, s.game.join(GPU)).unwrap();
    // its SHA is not ours: refused before anything is written
    assert!(enable_in(&mut s, "", true).unwrap_err().is_refusal());
    std::fs::remove_file(s.game.join(GPU)).unwrap();
    std::os::unix::fs::symlink(s.dir.join("nowhere"), s.game.join(GPU)).unwrap();
    let e = enable_in(&mut s, "", true).unwrap_err();
    assert_eq!(
        e.message(),
        "a file the plugin writes is a link in the game folder; leaving it alone"
    );
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
    assert!(!s.dir.join("nowhere").exists());
    // a failed turn-on is undone: the files written before the link go, and the game is not set up
    assert!(s.manifest.entries.is_empty());
    assert_eq!(listing(&s.game), [GPU]);
    // the library too, though its hard link could be renamed over it
    std::fs::remove_file(s.game.join(GPU)).unwrap();
    std::os::unix::fs::symlink(s.dir.join("nowhere"), s.game.join(FFX)).unwrap();
    let e = enable_in(&mut s, "", true).unwrap_err();
    assert!(
        e.message()
            .starts_with("a file the plugin writes is a link")
    );
    assert!(s.manifest.entries.is_empty() && s.game.join(FFX).is_symlink());
    assert_eq!(listing(&s.game), [FFX]);
    std::fs::remove_file(s.game.join(FFX)).unwrap();
    // a game that was on keeps its entry as it was
    enable_in(&mut s, "-dx12", true).unwrap();
    let on = s.manifest.entries[&70].clone();
    std::fs::remove_file(s.game.join(GPU)).unwrap();
    std::os::unix::fs::symlink(s.dir.join("nowhere"), s.game.join(GPU)).unwrap();
    enable_in(&mut s, "-dx12 -x", true).unwrap_err();
    assert_eq!(s.manifest.entries[&70], on);
    let saved = s.saved();
    assert_eq!(saved["70"]["files"], json!(on.files));
    assert_eq!(saved["70"]["launch_applied"], json!(on.launch_applied));
    assert_eq!(listing(&s.game), [SHIM, FFX, GPU]);
    // a failed Repair that already replaced the shim with a newer build: still ours, so turning off takes it
    std::fs::write(&s.shim, "shim v2").unwrap();
    enable_in(&mut s, "-dx12", true).unwrap_err();
    assert_eq!(std::fs::read(s.game.join(SHIM)).unwrap(), b"shim v2");
    let result = disable(&mut s.manifest, 70, "");
    assert!(result.kept.is_empty());
    assert_eq!(listing(&s.game), [GPU], "only the link");
    // a game folder that is itself a link (moved to another drive) works
    let mut s = setup();
    let moved = s.dir.join("sd/game");
    std::fs::create_dir_all(&moved).unwrap();
    std::fs::remove_dir(&s.game).unwrap();
    std::os::unix::fs::symlink(&moved, &s.game).unwrap();
    enable_in(&mut s, "", true).unwrap();
    assert_eq!(listing(&moved).len(), 3);
}

#[test]
#[cfg(unix)]
fn a_failed_turn_on_never_takes_a_file_it_did_not_create() {
    // the user's own copy of AMD's library (the same bytes as ours) stays
    let mut s = setup();
    std::fs::copy(&s.ffx, s.game.join(FFX)).unwrap();
    std::os::unix::fs::symlink(s.dir.join("nowhere"), s.game.join(GPU)).unwrap();
    enable_in(&mut s, "", true).unwrap_err();
    assert!(s.manifest.entries.is_empty());
    assert_eq!(
        listing(&s.game),
        [FFX, GPU],
        "the shim written now goes, the user's library stays"
    );
    // two app ids sharing one folder: a failed turn-on of the second leaves the first's files and status, also the
    // first's missing file it put back
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    std::fs::write(s.game.join(STATUS), "{}").unwrap();
    let first = s.manifest.entries[&70].clone();
    std::fs::remove_file(s.game.join(SHIM)).unwrap();
    std::fs::rename(s.game.join(GPU), s.dir.join("gpu")).unwrap();
    std::os::unix::fs::symlink(s.dir.join("nowhere"), s.game.join(GPU)).unwrap();
    let e = enable_as(&mut s, 71, "", true);
    assert!(e.unwrap_err().is_refusal());
    assert_eq!(s.manifest.entries.len(), 1);
    assert_eq!(s.manifest.entries[&70], first);
    assert_eq!(listing(&s.game), [SHIM, FFX, GPU, STATUS]);
}

#[test]
#[cfg(unix)]
fn a_failed_turn_on_after_the_game_moved_leaves_no_entry() {
    let mut s = setup();
    enable_in(&mut s, "-dx12", true).unwrap();
    let old = s.game.clone();
    s.game = s.dir.join("moved");
    std::fs::create_dir_all(&s.game).unwrap();
    std::os::unix::fs::symlink(s.dir.join("nowhere"), s.game.join(GPU)).unwrap();
    enable_in(&mut s, "WINEDLLOVERRIDES=amdxc64=n,b %command% -dx12", true).unwrap_err();
    // the old folder was emptied before the writes: nothing claims files there any more
    assert!(listing(&old).is_empty());
    assert_eq!(listing(&s.game), [GPU]);
    assert!(s.manifest.entries.is_empty());
    let saved = s.saved();
    assert_eq!(saved, json!({}));
}

#[test]
fn a_file_already_there_with_our_bytes_is_used_and_never_taken() {
    // the user's own copy of AMD's library: used as it is, not recorded, still there when the game is off
    let mut s = setup();
    std::fs::copy(&s.ffx, s.game.join(FFX)).unwrap();
    enable_in(&mut s, "", true).unwrap();
    let files = s.manifest.entries[&70].files.clone();
    assert_eq!(files.keys().collect::<Vec<_>>(), [SHIM, GPU]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (a, b) = (
            std::fs::metadata(&s.ffx).unwrap(),
            std::fs::metadata(s.game.join(FFX)).unwrap(),
        );
        assert_ne!(
            a.ino(),
            b.ino(),
            "the user's file, not replaced by a link to ours"
        );
    }
    // turned on again: still not ours
    enable_in(&mut s, "", true).unwrap();
    assert!(s.manifest.entries[&70].files.get(FFX).is_none());
    let result = disable(&mut s.manifest, 70, "");
    assert!(result.kept.is_empty());
    assert_eq!(listing(&s.game), [FFX]);
    // nor for a second game in the folder, where the first recorded the other files
    enable_as(&mut s, 70, "", true).unwrap();
    enable_as(&mut s, 71, "", true).unwrap();
    disable(&mut s.manifest, 70, "");
    disable(&mut s.manifest, 71, "");
    assert_eq!(listing(&s.game), [FFX]);
    // every file already there: the game is still set up, with nothing of its own to take away
    let mut s = setup();
    std::fs::copy(&s.ffx, s.game.join(FFX)).unwrap();
    std::fs::copy(&s.shim, s.game.join(SHIM)).unwrap();
    std::fs::write(s.game.join(GPU), "5390 150 20\n").unwrap();
    enable_in(&mut s, "", true).unwrap();
    assert!(s.manifest.entries[&70].files.is_empty());
    let saved = s.saved();
    assert_eq!(saved["70"]["files"], json!({}));
    disable(&mut s.manifest, 70, "");
    assert_eq!(listing(&s.game), [SHIM, FFX, GPU]);
}

/// The game's folder renamed with everything in it.
fn move_game(s: &mut Setup) -> PathBuf {
    let old = s.game.clone();
    s.game = s.dir.join("moved");
    std::fs::rename(&old, &s.game).unwrap();
    old
}

#[test]
fn repair_after_the_game_folder_moved_keeps_our_files_ours() {
    let mut s = setup();
    let applied = enable_in(&mut s, "-x", true).unwrap();
    let files = s.manifest.entries[&70].files.clone();
    move_game(&mut s);
    // a plugin update that did not find the shim in the old folder
    std::fs::write(&s.shim, "shim v2").unwrap();
    assert_eq!(refresh_shim(&mut s.manifest, &s.shim), 0);
    let applied = enable_in(&mut s, &applied, true).unwrap();
    assert_eq!(std::fs::read(s.game.join(SHIM)).unwrap(), b"shim v2");
    let entry = &s.manifest.entries[&70];
    assert_eq!(entry.target_dir, s.game.to_str().unwrap());
    assert_eq!(
        entry.files.keys().collect::<Vec<_>>(),
        files.keys().collect::<Vec<_>>()
    );
    let result = disable(&mut s.manifest, 70, &applied);
    assert_eq!(result.launch_options, "-x");
    assert!(listing(&s.game).is_empty() && s.manifest.entries.is_empty());
}

#[test]
fn only_files_that_moved_with_the_game_are_followed() {
    let ours_in = |s: &Setup| s.manifest.entries[&70].files.keys().cloned().collect();
    let put_all = |s: &Setup, dir: &Path| {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::copy(&s.shim, dir.join(SHIM)).unwrap();
        std::fs::copy(&s.ffx, dir.join(FFX)).unwrap();
        std::fs::write(dir.join(GPU), "5390 150 20\n").unwrap();
    };
    // a copy of the folder: ours are still in the old one
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    let (old, copied) = (s.game.clone(), s.dir.join("copied"));
    put_all(&s, &copied);
    follow(&mut s.manifest, 70, copied.to_str().unwrap());
    assert_eq!(s.manifest.entries[&70].target_dir, old.to_str().unwrap());
    disable(&mut s.manifest, 70, "");
    assert!(listing(&old).is_empty());
    assert_eq!(listing(&copied), [SHIM, FFX, GPU]);

    // the old folder is gone, the new one has the user's own copy of AMD's library
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    std::fs::remove_dir_all(&s.game).unwrap();
    s.game = s.dir.join("new");
    std::fs::create_dir_all(&s.game).unwrap();
    std::fs::copy(&s.ffx, s.game.join(FFX)).unwrap();
    enable_in(&mut s, "", true).unwrap();
    let ours: Vec<String> = ours_in(&s);
    assert_eq!(ours, [SHIM, GPU]);
    disable(&mut s.manifest, 70, "");
    assert_eq!(listing(&s.game), [FFX]);

    // the user's own library, there before the turn-on, moved with the rest
    let mut s = setup();
    std::fs::copy(&s.ffx, s.game.join(FFX)).unwrap();
    enable_in(&mut s, "", true).unwrap();
    move_game(&mut s);
    enable_in(&mut s, "", true).unwrap();
    let ours: Vec<String> = ours_in(&s);
    assert_eq!(ours, [SHIM, GPU]);
    disable(&mut s.manifest, 70, "");
    assert_eq!(listing(&s.game), [FFX]);

    // one of ours stayed behind (it goes), another changed on the way (it stays)
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    let old = move_game(&mut s);
    std::fs::create_dir_all(&old).unwrap();
    std::fs::copy(&s.ffx, old.join(FFX)).unwrap();
    std::fs::write(s.game.join(GPU), "the user's").unwrap();
    follow(&mut s.manifest, 70, s.game.to_str().unwrap());
    let ours: Vec<String> = ours_in(&s);
    assert_eq!(ours, [SHIM]);
    assert_eq!(s.saved()["70"]["target_dir"], s.game.to_str().unwrap());
    disable(&mut s.manifest, 70, "");
    assert!(listing(&old).is_empty());
    assert_eq!(listing(&s.game), [FFX, GPU]);

    // another game set up in the new folder used the files it found there: they stay the user's
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    std::fs::remove_dir_all(&s.game).unwrap();
    s.game = s.dir.join("new");
    put_all(&s, &s.game);
    enable_as(&mut s, 71, "", true).unwrap();
    enable_in(&mut s, "", true).unwrap();
    disable(&mut s.manifest, 70, "");
    disable(&mut s.manifest, 71, "");
    assert_eq!(listing(&s.game), [SHIM, FFX, GPU]);
}

#[test]
fn two_games_in_a_folder_that_moved_keep_the_files_until_the_last_is_off() {
    for last in [70, 71] {
        let mut s = setup();
        enable_as(&mut s, 70, "", true).unwrap();
        enable_as(&mut s, 71, "", true).unwrap();
        move_game(&mut s);
        for appid in [141 - last, last] {
            assert_eq!(listing(&s.game), [SHIM, FFX, GPU], "{last}");
            follow(&mut s.manifest, appid, s.game.to_str().unwrap());
            disable(&mut s.manifest, appid, "");
        }
        assert!(listing(&s.game).is_empty() && s.manifest.entries.is_empty());
    }
}

#[test]
fn a_card_mounted_elsewhere_is_followed() {
    let mut s = setup();
    s.game = s.dir.join("card/steamapps/common/Game");
    std::fs::create_dir_all(&s.game).unwrap();
    enable_in(&mut s, "", true).unwrap();
    std::fs::rename(s.dir.join("card"), s.dir.join("card1")).unwrap();
    // turned off while the game was not found: still recorded, and followed later
    assert_eq!(disable(&mut s.manifest, 70, "").stuck, [SHIM, FFX, GPU]);
    s.game = s.dir.join("card1/steamapps/common/Game");
    follow(&mut s.manifest, 70, s.game.to_str().unwrap());
    assert_eq!(finish_pending(&mut s.manifest), 1);
    assert!(listing(&s.game).is_empty() && s.manifest.entries.is_empty());
}

#[test]
#[cfg(unix)]
fn a_file_stuck_in_the_new_folder_stays_recorded_there() {
    let mut s = setup();
    let applied = enable_in(&mut s, "", true).unwrap();
    move_game(&mut s);
    use std::os::unix::fs::PermissionsExt;
    let mode = |m| std::fs::set_permissions(&s.game, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    if std::fs::write(s.game.join("probe"), "").is_ok() {
        return; // root ignores the folder's mode
    }
    follow(&mut s.manifest, 70, s.game.to_str().unwrap());
    let result = disable(&mut s.manifest, 70, &applied);
    mode(0o755);
    assert_eq!(result.stuck, [SHIM, FFX, GPU]);
    assert_eq!(finish_pending(&mut s.manifest), 1);
    assert!(listing(&s.game).is_empty() && s.manifest.entries.is_empty());
}

/// The files that cannot be read in the new folder: AMD's library, or all of them.
#[test]
#[cfg(unix)]
fn a_file_unreadable_in_the_new_folder_stays_recorded() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |s: &Setup, names: &[&str], m| {
        for name in names {
            let mode = std::fs::Permissions::from_mode(m);
            std::fs::set_permissions(s.game.join(name), mode).unwrap();
        }
    };
    for blocked in [&[FFX][..], &[SHIM, FFX, GPU]] {
        for repair in [false, true] {
            let mut s = setup();
            let applied = enable_in(&mut s, "", true).unwrap();
            // the library is a hard link to the plugin's own: a copy, as on a card
            std::fs::remove_file(s.game.join(FFX)).unwrap();
            std::fs::copy(&s.ffx, s.game.join(FFX)).unwrap();
            let old = move_game(&mut s);
            mode(&s, blocked, 0o000);
            if std::fs::File::open(s.game.join(FFX)).is_ok() {
                return; // root ignores the file's mode
            }
            if repair {
                let e = enable_in(&mut s, &applied, true).unwrap_err();
                assert!(e.message().starts_with("could not read "), "{e}");
                assert!(!old.exists());
            }
            follow(&mut s.manifest, 70, s.game.to_str().unwrap());
            assert_eq!(disable(&mut s.manifest, 70, &applied).stuck, blocked);
            mode(&s, blocked, 0o644);
            assert_eq!(finish_pending(&mut s.manifest), 1);
            assert!(listing(&s.game).is_empty() && s.manifest.entries.is_empty());
        }
    }
    // with the old card out, files that cannot be read prove no move: its own stay recorded
    let mut s = setup();
    s.game = s.dir.join("card/steamapps/common/Game");
    std::fs::create_dir_all(&s.game).unwrap();
    enable_in(&mut s, "", true).unwrap();
    let on_card = s.manifest.entries[&70].target_dir.clone();
    std::fs::rename(s.dir.join("card"), s.dir.join("out")).unwrap();
    s.game = s.dir.join("copy");
    std::fs::create_dir_all(&s.game).unwrap();
    std::fs::write(s.game.join(SHIM), "the user's").unwrap();
    mode(&s, &[SHIM], 0o000);
    follow(&mut s.manifest, 70, s.game.to_str().unwrap());
    assert_eq!(s.manifest.entries[&70].target_dir, on_card);
    assert_eq!(s.manifest.entries[&70].files.len(), 3);
}

#[test]
fn two_games_in_one_folder_keep_the_files_until_the_last_is_off() {
    for last in [70, 71] {
        let mut s = setup();
        enable_as(&mut s, 70, "", true).unwrap();
        enable_as(&mut s, 71, "-x", true).unwrap();
        // the second records the files as shared
        assert_eq!(s.manifest.entries[&71].files, s.manifest.entries[&70].files);
        std::fs::write(s.game.join(STATUS), "{}").unwrap();
        let first = 141 - last;
        let result = disable(&mut s.manifest, first, "");
        assert!(result.kept.is_empty());
        assert_eq!(listing(&s.game), [SHIM, FFX, GPU, STATUS], "{last}");
        disable(&mut s.manifest, last, "");
        assert!(listing(&s.game).is_empty(), "{last}");
        assert!(s.manifest.entries.is_empty());
    }
}

#[test]
fn a_manifest_of_1x_with_one_folder_under_two_games_keeps_it_for_the_other() {
    // 1.x recorded the files of a shared folder under each game
    let mut s = setup();
    enable_as(&mut s, 70, "", true).unwrap();
    let mut other = s.manifest.entries[&70].clone();
    other.launch_original = "-y".into();
    s.manifest.entries.insert(71, other);
    s.manifest.save().unwrap();
    std::fs::write(s.game.join(STATUS), "{}").unwrap();
    let mut s2 = Manifest::open(s.dir.join("settings/manifest.json"));
    disable(&mut s2, 70, "");
    assert_eq!(listing(&s.game), [SHIM, FFX, GPU, STATUS]);
    let result = disable(&mut s2, 71, "");
    assert!(result.kept.is_empty());
    assert!(listing(&s.game).is_empty());
    // a plugin update refreshes the shared shim once and both records, so the last game off still takes it
    for first in [70, 71] {
        let mut s = setup();
        enable_as(&mut s, 70, "", true).unwrap();
        enable_as(&mut s, 71, "", true).unwrap();
        std::fs::write(&s.shim, "shim v2").unwrap();
        assert_eq!(refresh_shim(&mut s.manifest, &s.shim), 1);
        assert_eq!(std::fs::read(s.game.join(SHIM)).unwrap(), b"shim v2");
        disable(&mut s.manifest, first, "");
        assert_eq!(listing(&s.game), [SHIM, FFX, GPU]);
        let result = disable(&mut s.manifest, 141 - first, "");
        assert!(result.kept.is_empty());
        assert!(listing(&s.game).is_empty());
    }
}

#[test]
#[cfg(unix)]
fn one_folder_reached_through_a_link_is_one_folder() {
    let mut s = setup();
    enable_as(&mut s, 70, "", true).unwrap();
    let link = s.dir.join("link");
    std::os::unix::fs::symlink(&s.game, &link).unwrap();
    let real = std::mem::replace(&mut s.game, link);
    enable_as(&mut s, 71, "", true).unwrap();
    s.game = real;
    disable(&mut s.manifest, 70, "");
    assert_eq!(listing(&s.game), [SHIM, FFX, GPU]);
    disable(&mut s.manifest, 71, "");
    assert!(listing(&s.game).is_empty());
}

#[test]
fn a_command_list_before_command_gets_ours_where_the_game_starts() {
    for (options, want) in [
        (
            "cd x && %command%",
            "cd x && WINEDLLOVERRIDES=amdxc64=n,b %command%",
        ),
        (
            r#"cd "my dir" && PROTON_LOG=1 %command% -x"#,
            r#"cd "my dir" && WINEDLLOVERRIDES=amdxc64=n,b PROTON_LOG=1 %command% -x"#,
        ),
        (
            "cd x && WINEDLLOVERRIDES=dxgi=n,b %command%",
            r#"cd x && WINEDLLOVERRIDES="dxgi=n,b;amdxc64=n,b" %command%"#,
        ),
        // an assignment in front of an earlier command is that command's
        (
            "WINEDLLOVERRIDES=dxgi=n cd x; %command%",
            "WINEDLLOVERRIDES=dxgi=n cd x; WINEDLLOVERRIDES=amdxc64=n,b %command%",
        ),
        (
            "a || %command%",
            "a || WINEDLLOVERRIDES=amdxc64=n,b %command%",
        ),
        (
            "a | %command%",
            "a | WINEDLLOVERRIDES=amdxc64=n,b %command%",
        ),
        (
            "a & %command%",
            "a & WINEDLLOVERRIDES=amdxc64=n,b %command%",
        ),
        (
            "( %command% )",
            "( WINEDLLOVERRIDES=amdxc64=n,b %command% )",
        ),
        (
            "cd x;A=1 %command%",
            "cd x;A=1 WINEDLLOVERRIDES=amdxc64=n,b %command%",
        ),
        (
            "cd x;_A=1 %command%",
            "cd x;_A=1 WINEDLLOVERRIDES=amdxc64=n,b %command%",
        ),
        // an operator right after a closing quote
        (
            r#"cd "x"; %command%"#,
            r#"cd "x"; WINEDLLOVERRIDES=amdxc64=n,b %command%"#,
        ),
        // the bracket of $( ) starts no command of the line
        (
            "A=$(date) %command%",
            "WINEDLLOVERRIDES=amdxc64=n,b A=$(date) %command%",
        ),
        // a wrapper after the operator: ours in front of it, as at the start of a line
        (
            "cd x && gamemoderun %command%",
            "cd x && WINEDLLOVERRIDES=amdxc64=n,b gamemoderun %command%",
        ),
        (
            "cd x; exec %command%",
            "cd x; WINEDLLOVERRIDES=amdxc64=n,b exec %command%",
        ),
        (
            "cd x && A=1 mangohud %command%",
            "cd x && WINEDLLOVERRIDES=amdxc64=n,b A=1 mangohud %command%",
        ),
        // after %command% the operators are the game's business: ours in front, as always
        (
            "%command% ; echo done",
            "WINEDLLOVERRIDES=amdxc64=n,b %command% ; echo done",
        ),
        (
            "%command% | tee log",
            "WINEDLLOVERRIDES=amdxc64=n,b %command% | tee log",
        ),
        // quoted or escaped they are text
        (
            r#"echo "a;b" 'c&d' e\|f %command%"#,
            r#"WINEDLLOVERRIDES=amdxc64=n,b echo "a;b" 'c&d' e\|f %command%"#,
        ),
    ] {
        let applied = with_token(options, false).unwrap();
        assert_eq!(applied, want, "{options}");
        assert!(has_token(&applied), "{applied}");
        // turned off untouched: the user's exact text; edited since: only ours goes
        let back = without_token(&applied, options, &applied);
        assert_eq!(back, options);
        let back = without_token(&format!("{applied} -e"), options, &applied);
        assert_eq!(back, format!("{options} -e"), "{options}");
    }
    assert_eq!(
        with_token("cd x && FSR_WATERMARK=1 %command%", true).unwrap(),
        "cd x && WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command%"
    );
    assert_eq!(
        with_token("FSR_WATERMARK=1 a; %command%", true).unwrap(),
        "FSR_WATERMARK=1 a; WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command%"
    );
    // ours in front of the line reaches only the first command (1.4.0 put it there)
    assert!(!has_token("WINEDLLOVERRIDES=amdxc64=n,b cd x && %command%"));
    assert!(!has_token("WINEDLLOVERRIDES=amdxc64=n,b a; %command%"));
    // %command% not where a command starts, or an overrides value cut by an operator: refused, never ours
    for options in [
        "cd x;cd y %command%",
        "cd x;a-b=1 %command%",
        "if a; then %command%; fi",
        "cd x && { %command%; }",
        "cd x && time %command%",
        "cd x && ! %command%",
        "cd x && mangohud \"a b\" %command%",
        "a 2>&1 %command%",
        "X=$(a; b) %command%",
        "$(a && b) %command%",
        "WINEDLLOVERRIDES=dxgi=n,b;d3d11=n %command%",
        "WINEDLLOVERRIDES=dxgi=n,b&&WINEDLLOVERRIDES=d3d11=n %command%",
        "cd x;WINEDLLOVERRIDES=dxgi=n %command%",
        "WINEDLLOVERRIDES=dxgi>log %command%",
    ] {
        assert_eq!(
            with_token(options, false).unwrap_err().message(),
            UNSAFE_OPTIONS,
            "{options}"
        );
        assert!(!has_token(&format!("{options} ")), "{options}");
        let mut s = setup();
        assert!(enable_in(&mut s, options, true).is_err());
        assert!(listing(&s.game).is_empty() && s.manifest.entries.is_empty());
        // hands-off: the user manages the options, so the game is set up
        enable_in(&mut s, options, false).unwrap();
    }
    // turning on and off keeps the user's text
    let mut s = setup();
    let options = "cd 'my dir' && %command% -x";
    let applied = enable_in(&mut s, options, true).unwrap();
    assert_eq!(
        applied,
        "cd 'my dir' && WINEDLLOVERRIDES=amdxc64=n,b %command% -x"
    );
    let result = disable(&mut s.manifest, 70, &applied);
    assert_eq!(result.launch_options, options);
}

#[test]
fn another_spelling_of_the_same_folder_keeps_the_games_files() {
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    let files = s.manifest.entries[&70].files.clone();
    let real = s.game.clone();
    #[allow(unused_mut, reason = "a link only on unix")]
    let mut spellings = vec![real.join(".")];
    #[cfg(unix)]
    {
        let link = s.dir.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        spellings.push(link);
    }
    for spelling in spellings {
        s.game = spelling;
        enable_in(&mut s, "", true).unwrap();
        assert_eq!(s.manifest.entries[&70].files, files, "{:?}", s.game);
        assert_eq!(s.manifest.entries[&70].target_dir, s.game.to_str().unwrap());
        assert_eq!(listing(&real), [SHIM, FFX, GPU], "{:?}", s.game);
    }
    disable(&mut s.manifest, 70, "");
    assert!(listing(&real).is_empty());
}

#[test]
fn files_recorded_but_never_written_are_harmless() {
    // a crash during a turn-on: the files about to be written are recorded, only the first got there
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    std::fs::remove_file(s.game.join(FFX)).unwrap();
    std::fs::remove_file(s.game.join(GPU)).unwrap();
    let crashed = s.manifest.entries[&70].clone();
    enable_in(&mut s, "", true).unwrap();
    assert_eq!(listing(&s.game), [SHIM, FFX, GPU]);
    assert_eq!(s.manifest.entries[&70].files, crashed.files);
    // turned off from there instead: the file written goes, the missing ones are no error
    std::fs::remove_file(s.game.join(FFX)).unwrap();
    std::fs::remove_file(s.game.join(GPU)).unwrap();
    let result = disable(&mut s.manifest, 70, "");
    assert!(result.kept.is_empty());
    assert!(listing(&s.game).is_empty());
}

#[test]
fn a_damaged_list_comes_back_from_its_good_copy_or_blocks_changes() {
    for (place, bad) in [
        ("/70/files/amdxcffx64.dll", json!(5)),
        ("/70/files", json!("x")),
        ("/70/target_dir", json!(5)),
        ("/70/launch_original", json!(null)),
        ("/70/launch_applied", json!(5)),
        ("", json!({"version": 2, "games": {}})),
        ("", json!({"70 ": {"target_dir": "/g", "files": {}}})),
    ] {
        for copy in [true, false] {
            let at = format!("{place} {bad}, copy {copy}");
            let mut s = setup();
            let applied = enable_in(&mut s, "gamemoderun %command%", true).unwrap();
            let path = s.dir.join("settings/manifest.json");
            let good = s.saved();
            if !copy {
                std::fs::remove_file(s.dir.join("settings/manifest.json.last-good")).unwrap();
            }
            let mut list = good.clone();
            *list.pointer_mut(place).unwrap() = bad.clone();
            std::fs::write(&path, list.to_string()).unwrap();
            s.manifest = Manifest::open(path);
            assert_ne!(s.manifest.recovered, "", "{at}");
            if copy {
                assert_eq!(s.saved(), good, "{at}");
                let off = disable(&mut s.manifest, 70, &applied);
                assert_eq!(off.launch_options, "gamemoderun %command%", "{at}");
                assert!(off.kept.is_empty() && listing(&s.game).is_empty(), "{at}");
            } else {
                assert!(s.manifest.problem.contains("is damaged"), "{at}");
                let e = enable_in(&mut s, &applied, true).unwrap_err();
                assert_eq!(e.message(), s.manifest.problem, "{at}");
                assert_eq!(finish_pending(&mut s.manifest), 0, "{at}");
                assert_eq!(s.saved(), list, "{at}");
                assert_eq!(listing(&s.game), [SHIM, FFX, GPU], "{at}");
            }
        }
    }
}

#[test]
fn a_plugin_update_takes_no_file_without_a_recorded_sha256() {
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    s.manifest.entries[&70].files[SHIM].clear();
    assert_eq!(refresh_shim(&mut s.manifest, &s.shim), 0);
    assert_eq!(disable(&mut s.manifest, 70, "").kept, [SHIM]);
    assert_eq!(listing(&s.game), [SHIM]);
}

#[test]
fn a_turn_off_is_saved_before_any_file_goes() {
    use dk::fs::fault;
    let mut s = setup();
    let applied = enable_in(&mut s, "-x", true).unwrap();
    fault::record();
    s.manifest.save().unwrap();
    let steps = fault::steps().len();
    fault::clear();
    // nothing after the first save gets to the disk
    fault::kill_at_step(steps);
    disable(&mut s.manifest, 70, &applied);
    fault::clear();
    assert!(listing(&s.game).is_empty());
    let entry = &s.saved()["70"];
    assert_eq!(
        (&entry["pending"], &entry["launch_applied"]),
        (&json!(true), &Value::Null)
    );
    assert_eq!(entry["files"].as_object().unwrap().len(), 3);
    // the list itself taken for a file of ours: already saved again when the files go, it is not the one recorded
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    let list = "../settings/manifest.json".to_owned();
    let digest = dk::fs::sha256_file(&s.game.join(&list)).unwrap();
    s.manifest.entries[&70].files = Files::from([(list.clone(), digest)]);
    assert_eq!(disable(&mut s.manifest, 70, "").kept, [list]);
}

#[test]
fn a_turn_off_not_saved_still_gives_the_options_back() {
    let mut s = setup();
    let applied = enable_in(&mut s, "-x", true).unwrap();
    let path = s.dir.join("settings/manifest.json");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let result = disable(&mut s.manifest, 70, &applied);
    let error = result.error.unwrap();
    assert!(
        error.starts_with("could not save the plugin's list of games set up ("),
        "{error}"
    );
    assert_eq!(result.launch_options, "-x");
    assert!(listing(&s.game).is_empty());
    assert!(s.manifest.entries.is_empty());
    // saved: no error
    let mut s = setup();
    let applied = enable_in(&mut s, "-x", true).unwrap();
    let result = disable(&mut s.manifest, 70, &applied);
    assert!(result.error.is_none());
    let saved = s.saved();
    assert_eq!(saved, json!({}));
}

#[test]
fn a_temp_link_already_gone_is_not_an_error() {
    let s = setup();
    remove_tmp(&s.dir.join("gone.fsr4i-tmp")).unwrap();
    // one that cannot be removed is (a folder, for every user)
    remove_tmp(&s.game).unwrap_err();
    // a re-install over our own link (rename does nothing there) still ends with one file
    link_or_copy(&s.ffx, &s.game.join(FFX)).unwrap();
    link_or_copy(&s.ffx, &s.game.join(FFX)).unwrap();
    assert_eq!(listing(&s.game), [FFX]);
}

#[test]
fn a_failed_save_is_undone_and_named() {
    let mut s = setup();
    std::fs::write(s.dir.join("settings"), "a file, not a folder").unwrap();
    let e = enable_in(&mut s, "", true).unwrap_err();
    assert!(e.is_refusal());
    assert!(
        e.message()
            .starts_with("could not save the plugin's list of games set up ("),
        "{}",
        e.message()
    );
    assert!(s.manifest.entries.is_empty());
    assert!(listing(&s.game).is_empty(), "the files written go again");
}

#[test]
fn launch_options_that_cannot_be_changed_safely_stop_the_install() {
    let mut s = setup();
    let options = r#"WINEDLLOVERRIDES="dxgi=n,b %command%"#;
    let e = enable_in(&mut s, options, true).unwrap_err();
    assert_eq!(e.message(), UNSAFE_OPTIONS);
    assert!(s.manifest.entries.is_empty());
    assert!(
        listing(&s.game).is_empty(),
        "refused before anything is written"
    );
    // left to the user, they are fine
    assert_eq!(enable_in(&mut s, options, false).unwrap(), options);
    assert_eq!(s.manifest.entries[&70].launch_original, options);
    // a game whose options were edited since: the watermark switch refuses, turning off leaves them
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    let e = set_watermark(&mut s.manifest, 70, options, true).unwrap_err();
    assert_eq!(e.message(), UNSAFE_OPTIONS);
    let result = disable(&mut s.manifest, 70, options);
    assert_eq!(result.launch_options, options);
}

#[test]
fn the_watermark_switch_keeps_the_users_own() {
    let mut s = setup();
    enable_in(&mut s, "FSR_WATERMARK=1 %command%", true).unwrap();
    let on = set_watermark(
        &mut s.manifest,
        70,
        "WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command%",
        false,
    );
    assert_eq!(
        on.unwrap().unwrap(),
        "WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command%"
    );
    assert_eq!(set_watermark(&mut s.manifest, 71, "", true).unwrap(), None);
    // ours goes again, and only ours
    let mut s = setup();
    let applied = enable_in(&mut s, "-x", true).unwrap();
    let on = set_watermark(&mut s.manifest, 70, &applied, true).unwrap();
    assert!(on.as_ref().unwrap().contains(WATERMARK));
    let off = set_watermark(&mut s.manifest, 70, &on.unwrap(), false).unwrap();
    assert_eq!(off.unwrap(), applied);
    let mut s = setup();
    enable_in(&mut s, "", false).unwrap();
    assert_eq!(
        set_watermark(&mut s.manifest, 70, "", true).unwrap(),
        None,
        "hands-off games are the user's"
    );
}

#[test]
fn a_damaged_manifest_blocks_changes() {
    let mut s = setup();
    std::fs::create_dir_all(s.dir.join("settings")).unwrap();
    std::fs::write(s.dir.join("settings/manifest.json"), r#"[{"70": {}}]"#).unwrap();
    let mut manifest = Manifest::open(s.dir.join("settings/manifest.json"));
    assert!(
        manifest
            .problem
            .starts_with("The list of games set up is damaged")
    );
    assert_ne!(manifest.recovered, "");
    assert!(manifest.save().unwrap_err().is_refusal());
    // turning a game on says why, and leaves its folder alone
    s.manifest = manifest;
    let e = enable_in(&mut s, "", true).unwrap_err();
    assert_eq!(e.message(), s.manifest.problem);
    assert!(listing(&s.game).is_empty());
}

#[test]
fn dates_are_read_as_the_shim_writes_them() {
    let at = epoch;
    assert_eq!(at("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(at("2026-10-10T10:10:10Z"), Some(1791627010));
    assert_eq!(at("2024-02-29t1:2:3z"), Some(1709168523));
    assert_eq!(at("2023-02-29T00:00:00Z"), None);
    // a century is a leap year only when 400 divides it; there is no year 0
    assert_eq!(at("2000-02-29T00:00:00Z"), Some(951782400));
    assert_eq!(at("1900-02-29T00:00:00Z"), None);
    assert_eq!(at("0001-01-01T00:00:00Z"), Some(-62135596800));
    assert_eq!(at("0000-01-01T00:00:00Z"), None);
    assert_eq!(at("2026-10-10T10:10:10"), None);
    assert_eq!(at("5"), None);
}

#[test]
fn only_the_temp_names_we_ever_wrote_are_leftovers() {
    use std::ffi::OsStr;
    for name in [
        "amdxcffx64.dll.0123456789ab.fsr4i-tmp",
        "amdxcffx64.dll.fsr4i-tmp",
        "amdxc64.dll.fsr4i-tmp",
        "fsr4injector.gpu.fsr4i-tmp",
    ] {
        assert!(is_leftover(OsStr::new(name)), "{name}");
    }
    for name in [
        "amdxcffx64.dll",
        "amdxcffx64.dll.0123456789AB.fsr4i-tmp",
        "amdxcffx64.dll.0123456789a.fsr4i-tmp",
        "amdxcffx64.dll.0123456789abc.fsr4i-tmp",
        "amdxc64.dll.0123456789ab.fsr4i-tmp",
        "other.dll.fsr4i-tmp",
        "amdxcffx64.dll.0123456789ab.fsr4i-tmp.bak",
        ".amdxcffx64.dll.0123456789ab.fsr4i-tmp",
        "fsr4i-tmp",
    ] {
        assert!(!is_leftover(OsStr::new(name)), "{name}");
    }
}

#[test]
fn leftover_temp_files_are_removed_and_nothing_else() {
    let s = setup();
    let other = s.dir.join("other");
    std::fs::create_dir_all(&other).unwrap();
    for (folder, name) in [
        (&s.game, "amdxcffx64.dll.0123456789ab.fsr4i-tmp"),
        (&s.game, "amdxcffx64.dll.ba9876543210.fsr4i-tmp"),
        (&other, "amdxc64.dll.fsr4i-tmp"),
    ] {
        std::fs::write(folder.join(name), "left").unwrap();
    }
    std::fs::write(s.game.join("amdxcffx64.dll"), "the game's").unwrap();
    std::fs::write(s.game.join("notes.fsr4i-tmp"), "not ours").unwrap();
    // a folder with the name is not a file
    std::fs::create_dir(s.game.join("fsr4injector.gpu.fsr4i-tmp")).unwrap();
    let missing = s.dir.join("gone");
    assert_eq!(
        remove_leftovers([s.game.as_path(), other.as_path(), missing.as_path()]),
        3
    );
    assert_eq!(
        listing(&s.game),
        [
            "amdxcffx64.dll",
            "fsr4injector.gpu.fsr4i-tmp",
            "notes.fsr4i-tmp"
        ]
    );
    assert!(listing(&other).is_empty());
    assert_eq!(remove_leftovers([s.game.as_path()]), 0);
}

#[test]
#[cfg(unix)]
fn a_leftover_name_that_is_a_link_is_left_alone() {
    let s = setup();
    let outside = s.dir.join("outside.dll");
    std::fs::write(&outside, "keep").unwrap();
    let link = s.game.join("amdxcffx64.dll.0123456789ab.fsr4i-tmp");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert_eq!(remove_leftovers([s.game.as_path()]), 0);
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
}

/// Options where ours goes into a later WINEDLLOVERRIDES than another one before %command% (gamescope's own
/// environment, a command before `&&`), each turned on and then edited at the end.
const NESTED_OVERRIDES: [&str; 3] = [
    r#"WINEDLLOVERRIDES="d3d11=n;amdxc64=b" gamescope -- env WINEDLLOVERRIDES= %command%"#,
    "WINEDLLOVERRIDES=amdxc64=b gamescope -- env WINEDLLOVERRIDES=dxgi=n %command%",
    r#"WINEDLLOVERRIDES="d3d11=n;amdxc64=b" cd x && env WINEDLLOVERRIDES= gamemoderun %command%"#,
];

#[test]
fn turning_off_after_an_edit_changes_only_the_overrides_the_game_gets() {
    for original in NESTED_OVERRIDES {
        let applied = with_token(original, false).unwrap();
        let back = without_token(&format!("{applied} -x"), original, &applied);
        assert_eq!(back, format!("{original} -x"), "{original}");
    }
}

#[test]
#[cfg(unix)]
fn the_game_gets_the_same_overrides_after_turning_off_as_before() {
    // what the game sees under sh: %command% prints its WINEDLLOVERRIDES, gamescope and gamemoderun run the rest
    let dir = crate::service::tests::TempDir::new();
    let bin = dir.join("bin");
    std::fs::create_dir_all(dir.join("x")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    for (name, body) in [
        (
            "gamescope",
            "while [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"",
        ),
        ("gamemoderun", "exec \"$@\""),
    ] {
        use std::os::unix::fs::PermissionsExt;
        let path = bin.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let game_gets = |options: &str| {
        let line = options.replace(
            "%command%",
            r#"sh -c 'printf "[%s]" "${WINEDLLOVERRIDES-unset}"' game"#,
        );
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let out = std::process::Command::new("sh")
            .args(["-c", &line])
            .current_dir(dir.join("."))
            .env("PATH", path)
            .env_remove("WINEDLLOVERRIDES")
            .output()
            .unwrap();
        assert!(out.status.success(), "{line}");
        String::from_utf8(out.stdout).unwrap()
    };
    for original in NESTED_OVERRIDES {
        let applied = with_token(original, false).unwrap();
        assert!(game_gets(&applied).contains("amdxc64=n,b"), "{applied}");
        let back = without_token(&format!("{applied} -x"), original, &applied);
        let before = game_gets(&format!("{original} -x"));
        assert_eq!(game_gets(&back), before, "{original}");
    }
}

#[test]
fn a_turn_on_that_never_finished_is_off_and_its_files_go() {
    // a crash while the files were written: the entry as saved before them, the shim there, the rest not
    let mut s = setup();
    enable_in(&mut s, "-x", true).unwrap();
    s.manifest.entries[&70].pending = true;
    s.manifest.entries[&70].launch_applied = None;
    std::fs::remove_file(s.game.join(FFX)).unwrap();
    std::fs::write(s.game.join(GPU), "the user's own").unwrap();
    std::fs::write(s.game.join("game.exe"), "x").unwrap();
    assert!(s.manifest.entries[&70].pending);
    assert_eq!(finish_pending(&mut s.manifest), 1);
    assert!(s.manifest.entries.is_empty());
    assert_eq!(
        listing(&s.game),
        [GPU, "game.exe"],
        "only a file still ours goes"
    );
    // a game that is on is left alone
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    assert!(!s.manifest.entries[&70].pending);
    assert_eq!(finish_pending(&mut s.manifest), 0);
    assert_eq!(listing(&s.game), [SHIM, FFX, GPU]);
    // turned on again instead: finished, and on
    s.manifest.entries[&70].pending = true;
    std::fs::remove_file(s.game.join(FFX)).unwrap();
    enable_in(&mut s, "", true).unwrap();
    assert!(!s.manifest.entries[&70].pending);
    assert_eq!(listing(&s.game), [SHIM, FFX, GPU]);
}

#[test]
#[cfg(unix)]
fn a_file_turning_off_cannot_delete_stays_recorded() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |s: &Setup, m| {
        std::fs::set_permissions(&s.game, std::fs::Permissions::from_mode(m)).unwrap();
    };
    let mut s = setup();
    let applied = enable_in(&mut s, "-x", true).unwrap();
    mode(&s, 0o555);
    if std::fs::write(s.game.join("probe"), "").is_ok() {
        return; // root ignores the folder's mode
    }
    let result = disable(&mut s.manifest, 70, &applied);
    mode(&s, 0o755);
    assert_eq!(result.launch_options, "-x");
    assert!(result.kept.is_empty());
    assert_eq!(result.stuck, [SHIM, FFX, GPU]);
    let entry = &s.manifest.entries[&70];
    assert!(entry.pending);
    assert_eq!(entry.launch_applied, None);
    assert_eq!(entry.files.len(), 3);
    // still ours on the next turn-on, never the user's
    enable_in(&mut s, "-x", true).unwrap();
    assert_eq!(s.manifest.entries[&70].files.len(), 3);
    // or taken out when the plugin starts again
    let applied = s.manifest.entries[&70].launch_applied.clone();
    mode(&s, 0o555);
    disable(&mut s.manifest, 70, &applied.unwrap());
    mode(&s, 0o755);
    assert_eq!(finish_pending(&mut s.manifest), 1);
    assert!(s.manifest.entries.is_empty());
    assert!(listing(&s.game).is_empty());
}

#[test]
#[cfg(unix)]
fn a_file_turning_off_cannot_read_stays_recorded() {
    use std::os::unix::fs::PermissionsExt;
    let mut s = setup();
    let applied = enable_in(&mut s, "-x", true).unwrap();
    let file = s.game.join(SHIM);
    let mode = |m| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    if std::fs::File::open(&file).is_err() {
        // root ignores the file's mode
        let result = disable(&mut s.manifest, 70, &applied);
        assert_eq!(result.launch_options, "-x");
        assert!(result.kept.is_empty());
        assert_eq!(result.stuck, [SHIM]);
        assert_eq!(listing(&s.game), [SHIM]);
        assert!(s.manifest.entries[&70].pending);
        assert_eq!(finish_pending(&mut s.manifest), 0, "still unreadable");
        mode(0o644);
        let mut next = Manifest::open(s.dir.join("settings/manifest.json"));
        assert_eq!(finish_pending(&mut next), 1);
        assert!(next.entries.is_empty() && listing(&s.game).is_empty());
    }
    // a regular file whose read fails for every user, root too (EIO at address 0)
    let files = Files::from([("mem".to_owned(), "00".to_owned())]);
    let removed = remove_ours(Path::new("/proc/self"), &files);
    assert_eq!(removed, (vec![], vec!["mem".to_owned()]));
}

#[test]
#[cfg(unix)]
fn a_folder_turning_off_cannot_look_into_stays_recorded() {
    use std::os::unix::fs::PermissionsExt;
    for blocked in [0o600, 0o000] {
        let mut s = setup();
        let applied = enable_in(&mut s, "-x", true).unwrap();
        let mode =
            |m| std::fs::set_permissions(&s.game, std::fs::Permissions::from_mode(m)).unwrap();
        mode(blocked);
        if std::fs::metadata(s.game.join(SHIM)).is_ok() {
            mode(0o755);
            return; // root ignores the folder's mode
        }
        let result = disable(&mut s.manifest, 70, &applied);
        let again = finish_pending(&mut s.manifest);
        mode(0o755);
        assert_eq!(result.launch_options, "-x");
        assert!(result.kept.is_empty());
        assert_eq!(result.stuck, [SHIM, FFX, GPU], "{blocked:o}");
        assert_eq!(again, 0, "still closed");
        assert_eq!(s.manifest.entries[&70].files.len(), 3);
        assert_eq!(finish_pending(&mut s.manifest), 1);
        assert!(s.manifest.entries.is_empty() && listing(&s.game).is_empty());
    }
}

#[test]
fn files_that_are_gone_are_not_kept_recorded() {
    // deleted one by one, or with the folder, where a file of its name is now
    for folder in [false, true] {
        let mut s = setup();
        let applied = enable_in(&mut s, "", true).unwrap();
        std::fs::remove_dir_all(&s.game).unwrap();
        if folder {
            std::fs::write(&s.game, "a file").unwrap();
        } else {
            std::fs::create_dir(&s.game).unwrap();
        }
        let result = disable(&mut s.manifest, 70, &applied);
        assert!(result.kept.is_empty() && result.stuck.is_empty());
        assert!(s.manifest.entries.is_empty());
    }
}

#[test]
fn what_the_user_put_in_place_of_our_file_never_keeps_the_game_recorded() {
    let replaced = |put: &dyn Fn(&Path)| {
        let mut s = setup();
        let applied = enable_in(&mut s, "", true).unwrap();
        std::fs::remove_file(s.game.join(SHIM)).unwrap();
        put(&s.game.join(SHIM));
        let result = disable(&mut s.manifest, 70, &applied);
        assert_eq!(result.kept, [SHIM]);
        assert!(result.stuck.is_empty());
        assert!(s.manifest.entries.is_empty());
        assert_eq!(listing(&s.game), [SHIM]);
    };
    replaced(&|path| std::fs::create_dir(path).unwrap());
    #[cfg(unix)] // a link to a file that cannot be read
    replaced(&|path| std::os::unix::fs::symlink("/proc/self/mem", path).unwrap());
    #[cfg(unix)] // a link to itself: whether its file is there cannot be told
    replaced(&|path| std::os::unix::fs::symlink(path, path).unwrap());
}

#[test]
fn a_failed_turn_on_keeps_the_files_it_could_not_take_back_recorded() {
    let mut s = setup();
    let card = s.dir.join("card");
    s.game = card.join("steamapps/common/Game/bin");
    std::fs::create_dir_all(&s.game).unwrap();
    enable_in(&mut s, "", true).unwrap();
    // as enable leaves it when a write fails: recorded, not on, one file created
    s.manifest.entries[&70].pending = true;
    let digest = s.manifest.entries[&70].files[SHIM].clone();
    let written = Files::from([(SHIM.to_owned(), digest)]);
    std::fs::remove_file(s.game.join(FFX)).unwrap();
    std::fs::remove_file(s.game.join(GPU)).unwrap();
    let out = s.dir.join("taken out");
    std::fs::rename(&card, &out).unwrap();
    let target = s.game.to_str().unwrap();
    roll_back(&mut s.manifest, 70, target, None, written, &[SHIM.into()]);
    std::fs::rename(&out, &card).unwrap();
    let mut next = Manifest::open(s.dir.join("settings/manifest.json"));
    assert!(next.entries[&70].pending);
    let files = &next.entries[&70].files;
    assert_eq!(files.keys().collect::<Vec<_>>(), [SHIM]);
    assert_eq!(finish_pending(&mut next), 1);
    assert!(next.entries.is_empty() && listing(&s.game).is_empty());
}

/// The plugin killed (Decky stops it after 5 s) or out of space at every step of a turn-on: the next start finds the
/// game on with all its files, or off with none, and nothing else in its folder. `far`: no hard link (an SD card).
#[test]
#[cfg(unix)]
fn a_turn_on_cut_at_any_step_ends_on_or_off_never_between() {
    use dk::fs::fault;
    let start = || {
        let mut s = setup();
        std::fs::write(s.game.join("game.exe"), "x").unwrap();
        // a file on another file system cannot be hard-linked, so the library is copied (root reads no linked one)
        s.ffx = "/proc/self/cmdline".into();
        s
    };
    let mut s = start();
    fault::record();
    enable_in(&mut s, "-x", true).unwrap();
    let steps = fault::steps().len();
    fault::clear();
    assert!(steps > 12, "{steps}");
    let (mut on, mut off) = (0, 0);
    let (mut in_folder, mut in_list) = (false, false);
    for step in 0..steps {
        for kill in [true, false] {
            let mut s = start();
            match kill {
                true => fault::kill_at_step(step),
                false => fault::fail_at_step(step, fault::ENOSPC),
            }
            let answer = enable_in(&mut s, "-x", true);
            fault::clear();
            let at = format!("step {step}, kill {kill}");
            if !kill {
                let shown = s.manifest.entries.get(&70).is_some_and(|e| !e.pending);
                assert_eq!(answer.is_ok(), shown, "{at}");
                if let Err(e) = &answer {
                    let said = e.message();
                    let folder = said.starts_with("could not write to the game folder (");
                    let list =
                        said.starts_with("could not save the plugin's list of games set up (");
                    assert!(folder || list, "{at}: {e}");
                    (in_folder, in_list) = (in_folder || folder, in_list || list);
                }
            }
            let mut next = Manifest::open(s.dir.join("settings/manifest.json"));
            assert_eq!(next.problem, "", "{at}");
            remove_leftovers([s.game.as_path()]);
            finish_pending(&mut next);
            if next.entries.get(&70).is_some_and(|e| !e.pending) {
                on += 1;
                assert_eq!(listing(&s.game), [SHIM, FFX, GPU, "game.exe"], "{at}");
            } else {
                off += 1;
                assert_eq!(listing(&s.game), ["game.exe"], "{at}");
            }
        }
    }
    assert!(on > 0 && off > 0, "on {on}, off {off}");
    assert!(in_folder && in_list, "each failure names its place");
}

#[test]
fn a_watermark_not_saved_changes_nothing() {
    let mut s = setup();
    enable_in(&mut s, "-x", true).unwrap();
    let before = s.manifest.entries.clone();
    let options = before[&70].launch_applied.clone().unwrap();
    dk::fs::fault::fail_at_step(1, dk::fs::fault::ENOSPC);
    let answer = set_watermark(&mut s.manifest, 70, &options, true);
    dk::fs::fault::clear();
    assert!(answer.unwrap_err().is_refusal());
    assert_eq!(s.manifest.entries, before);
}

/// Options typed while the game is on survive Repair (a second enable) and the watermark switch.
#[test]
fn an_edit_before_repair_or_the_watermark_is_given_back() {
    for original in ["", "-dx12", "WINEDLLOVERRIDES=dxgi=n,b %command%"] {
        for repair in [true, false] {
            let mut s = setup();
            let applied = enable_in(&mut s, original, true).unwrap();
            let edited = format!("mangohud {applied} -x");
            let direct = without_token(&edited, original, &applied);
            let now = match repair {
                true => enable_in(&mut s, &edited, true).unwrap(),
                false => set_watermark(&mut s.manifest, 70, &edited, true)
                    .unwrap()
                    .unwrap(),
            };
            let result = disable(&mut s.manifest, 70, &now);
            assert_eq!(result.launch_options, direct, "{original} {repair}");
            assert!(direct.starts_with("mangohud "));
        }
    }
    // nothing edited: the exact text, also after both
    let mut s = setup();
    let options = "WINEDLLOVERRIDES=\"dxgi=n,b;\"  %command%  -x";
    let now = enable_in(&mut s, options, true).unwrap();
    let now = enable_in(&mut s, &now, true).unwrap();
    let now = set_watermark(&mut s.manifest, 70, &now, true).unwrap();
    let result = disable(&mut s.manifest, 70, &now.unwrap());
    assert_eq!(result.launch_options, options);
    // on with the options left to the user, who pasted ours: Repair with the automatic option on takes them over
    let mut s = setup();
    enable_in(&mut s, "", false).unwrap();
    let pasted = format!("{TOKEN} mangohud %command%");
    let now = enable_in(&mut s, &pasted, true).unwrap();
    let result = disable(&mut s.manifest, 70, &now);
    assert_eq!(result.launch_options, "mangohud %command%");
}

#[test]
fn a_game_on_a_drive_that_is_not_connected_is_not_forgotten() {
    let mut s = setup();
    let card = s.dir.join("card");
    s.game = card.join("steamapps/common/Game/bin");
    std::fs::create_dir_all(&s.game).unwrap();
    let applied = enable_in(&mut s, "-x", true).unwrap();
    let out = s.dir.join("taken out");
    std::fs::rename(&card, &out).unwrap();
    let result = disable(&mut s.manifest, 70, &applied);
    assert_eq!(result.launch_options, "-x");
    assert_eq!(result.stuck, [SHIM, FFX, GPU]);
    assert!(s.manifest.entries[&70].pending);
    assert_eq!(finish_pending(&mut s.manifest), 0, "still not there");
    std::fs::rename(&out, &card).unwrap();
    assert_eq!(finish_pending(&mut s.manifest), 1);
    assert!(listing(&s.game).is_empty() && s.manifest.entries.is_empty());
    // uninstalled while the library is there: nothing to wait for
    let applied = enable_in(&mut s, "", true).unwrap();
    std::fs::remove_dir_all(card.join("steamapps/common/Game")).unwrap();
    let result = disable(&mut s.manifest, 70, &applied);
    assert!(result.stuck.is_empty() && s.manifest.entries.is_empty());
}

#[test]
#[cfg(unix)]
fn a_missing_folder_outside_steam_counts_as_a_drive_only_when_one_was_there() {
    assert!(drive_missing(Path::new(
        "/run/media/fsr4i-nobody/card/Games/x"
    )));
    // only there: another missing folder on /run's file system is no card
    assert!(!drive_missing(Path::new("/run/fsr4i-nobody/Games/x")));
    let dir = crate::service::tests::TempDir::new();
    assert!(!drive_missing(&dir.join("Games/x")));
    std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("link")).unwrap();
    assert!(drive_missing(&dir.join("link/bin")));
}

/// 1.4.0's Repair recorded an edit (here Decky Launch Options' wrapper) only in launch_applied.
#[test]
fn options_only_in_launch_applied_are_given_back() {
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    let applied = format!("{TOKEN} ~/.dlo/run %command%");
    s.manifest.entries[&70].launch_applied = Some(applied.clone());
    // Repair on 2.0.0
    let now = enable_in(&mut s, &applied, true).unwrap();
    let result = disable(&mut s.manifest, 70, &now);
    assert_eq!(result.launch_options, "~/.dlo/run %command%");
}

#[test]
fn launch_options_our_entry_cannot_be_taken_out_of_are_said() {
    let mut s = setup();
    let applied = enable_in(&mut s, "", true).unwrap();
    let broken = format!("{applied} \"-x");
    let result = disable(&mut s.manifest, 70, &broken);
    assert_eq!(result.launch_options, broken);
    assert!(result.error.is_some(), "{result:?}");
    // broken without our entry, or the same text as the game's own argument: nothing left to take out
    for options in ["%command% \"-x", "%command% WINEDLLOVERRIDES=amdxc64=n,b"] {
        enable_in(&mut s, "", true).unwrap();
        let result = disable(&mut s.manifest, 70, options);
        assert_eq!(result.launch_options, options);
        assert!(result.error.is_none(), "{result:?}");
    }
}

#[test]
fn launch_options_the_plugin_does_not_manage_come_back_to_the_letter() {
    let mut s = setup();
    let typed = " -novid  %command% ";
    assert_eq!(enable_in(&mut s, typed, false).unwrap(), typed);
    for _ in ["on", "off already"] {
        let result = disable(&mut s.manifest, 70, typed);
        assert_eq!(result.launch_options, typed);
    }
    // 1.x recorded such a game with null; our entry, typed in by hand, is the user's
    let typed = "WINEDLLOVERRIDES=amdxc64=n,b %command%";
    enable_in(&mut s, typed, false).unwrap();
    s.manifest.entries[&70].launch_applied = None;
    let result = disable(&mut s.manifest, 70, typed);
    assert_eq!(result.launch_options, typed);
}

#[test]
fn launch_options_steam_did_not_return_are_not_called_changed() {
    let (verdict, _) = session_verdict(None, 1.0, None, true);
    assert_eq!(verdict, "missed");
}

/// Launch options as people write them, whole and broken.
fn launch_options() -> impl Strategy<Value = String> {
    let word = prop_oneof![
        4 => Just("%command%".to_owned()),
        6 => prop::sample::select(vec![
            "gamemoderun", "PROTON_LOG=1", "A='1  2'", "cd", "/x", "&&", ";", "cd x;", "if", "--", "env", "-x",
            WATERMARK, TOKEN, "WINEDLLOVERRIDES=", "WINEDLLOVERRIDES='a=n;amdxc64=b'", "WINEDLLOVERRIDES=amdxc64=b",
            "WINEDLLOVERRIDES=\"dxgi=n,b; d3d11,AMDXC64=n,b\"", "'%command%'", "\"", "\\", "$(a", ")",
        ]).prop_map(str::to_owned),
        2 => "WINEDLLOVERRIDES=[\"']?[a-z0-9,=;. ]{0,16}[\"']?",
        2 => "\\PC{0,8}",
    ];
    vec((word, "[ \t]{1,2}"), 0..7)
        .prop_map(|words| words.into_iter().map(|(w, s)| w + &s).collect())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    #[test]
    fn words_split_again_the_same(options in launch_options(), any in any::<String>()) {
        for options in [options, any] {
            if let Ok((words, command)) = super::parse(&options) {
                let again = words.join(" ");
                prop_assert_eq!(super::parse(&again).unwrap(), (words, command));
            }
            let _ = (has_token(&options), original_options(&options));
        }
    }

    #[test]
    fn options_taken_are_loaded_and_given_back(options in launch_options(), watermark in any::<bool>()) {
        let Ok(applied) = with_token(&options, watermark) else {
            return Ok(()); // refused: left alone
        };
        prop_assert!(has_token(&applied), "{}", applied);
        prop_assert_eq!(with_token(&applied, watermark).unwrap(), &applied[..], "Repair changes nothing");
        // with our entry typed in by hand there is no text to give back to the letter
        if words(&options).unwrap().iter().any(|w| holds_ours(w)) {
            return Ok(());
        }
        let mut entry = Entry::new("/g", &original_options(&options));
        entry.launch_applied = Some(applied.clone());
        prop_assert_eq!(restored_options(&entry, &applied), strip(&options));
        // a word added since stays, ours goes
        let edited = restored_options(&entry, &format!("{applied} -added"));
        prop_assert!(edited.ends_with(" -added") && !has_token(&edited), "{}", edited);
    }

    #[test]
    fn dates_read_back_and_never_panic(
        secs in -62_135_596_800i64..253_402_300_799, any in any::<String>(),
        like in "[0-9]{4}-[0-9 ]{1,2}-[0-9 ]{1,2}T[0-9]{1,2}:[0-9]{1,2}:[0-9]{1,2}Z",
    ) {
        prop_assert_eq!(epoch(&dk::time::iso(secs)), Some(secs));
        let _ = (epoch(&any), epoch(&like));
    }
}

/// Any JSON value.
fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(|b| json!(b)),
        any::<i64>().prop_map(|n| json!(n)),
        "\\PC{0,8}".prop_map(|s| json!(s)),
    ];
    leaf.prop_recursive(3, 12, 4, |value| {
        prop_oneof![
            vec(value.clone(), 0..4).prop_map(|v| json!(v)),
            prop::collection::btree_map("[a-z]{0,4}", value, 0..4).prop_map(|m| json!(m)),
        ]
    })
}

/// What the shim writes, with a field here and there of any other kind.
fn any_status() -> impl Strategy<Value = Map<String, Value>> {
    let known = prop::sample::select(vec![
        "INT8",
        "FP8",
        "FSR3",
        "unknown",
        "0x80070057",
        "* 4.1.2 *",
        "2026-10-10T10:10:10Z",
    ]);
    let value = prop_oneof![known.prop_map(|s| json!(s)), any_json()];
    let keys = [
        "ffx_requested",
        "active",
        "dll_loaded",
        "family",
        "gpu",
        "last_hr",
        "provider",
        "started",
    ];
    prop::collection::btree_map(prop::sample::select(keys.to_vec()), value, 0..9)
        .prop_map(|m| m.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

#[test]
fn files_nested_too_deep_are_refused() {
    let dir = TempDir::new();
    let deep = format!("{{\"70\":{}", "[".repeat(200_000));
    std::fs::write(dir.join(STATUS), &deep).unwrap();
    let entry = Entry::new(dir.0.to_str().unwrap(), "");
    assert_eq!(read_status(&entry), None);
    std::fs::write(dir.join("manifest.json"), &deep).unwrap();
    assert_ne!(Manifest::open(dir.join("manifest.json")).problem, "");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn any_status_gets_a_verdict(
        status in any_status(), cut in any::<prop::sample::Index>(), any in vec(any::<u8>(), 0..80),
    ) {
        let dir = TempDir::new();
        let entry = Entry::new(dir.0.to_str().unwrap(), "");
        let data = serde_json::to_vec(&status).unwrap();
        for bad in [&data[..cut.index(data.len())], &any] {
            std::fs::write(dir.join(STATUS), bad).unwrap();
            prop_assert_eq!(read_status(&entry), None);
        }
        // a path in a Windows code page does not cost the rest
        let odd = [&data[..data.len() - 1], if status.is_empty() { b"" } else { b"," }, b"\"path\":\"\xb3\"}"].concat();
        std::fs::write(dir.join(STATUS), odd).unwrap();
        let read = read_status(&entry).unwrap();
        let path = read.raw.ends_with("\"path\":\"\u{FFFD}\"}");
        prop_assert!(path);
        // each field as it is, whatever kind the others have
        for (key, got) in [("active", &read.active), ("last_hr", &read.last_hr), ("provider", &read.provider)] {
            prop_assert_eq!(got, &text(status.get(key)), "{}", key);
        }
        let (word, reason) = verdict(Some(&read));
        prop_assert!(["ok", "unused", "failed", "unknown"].contains(&word) && !reason.is_empty());
        let ran = status.get("active").is_some_and(|a| a == "INT8" || a == "FP8");
        prop_assert_eq!(word == "ok", ran && flag(status.get("ffx_requested")));
        session_verdict(Some(&read), 1.0, Some(""), true);
        prop_assert!(running_model(Some(&read), Some(1.0)).is_none() || word == "ok");
    }

    #[test]
    fn a_list_reads_back_and_a_damaged_one_is_never_taken_for_empty(
        games in prop::collection::btree_map(any::<u32>(), ("\\PC{1,12}", any_json()), 1..4),
        cut in any::<prop::sample::Index>(), any in vec(any::<u8>(), 1..60), bad in any_json(),
    ) {
        let dir = TempDir::new();
        let file = dir.join("manifest.json");
        let mut list = Map::new();
        for (id, (folder, more)) in &games {
            let entry = json!({"target_dir": folder, "files": {SHIM: "ab"}, "launch_original": folder, "more": more});
            list.insert(id.to_string(), entry);
        }
        let on_disk = |file: &Path| serde_json::from_slice::<Map<String, Value>>(&std::fs::read(file).unwrap()).unwrap();
        // a failure of any kind costs nothing else, and every value stays as it was
        for entry in list.values_mut() {
            entry["failed"] = bad.clone();
        }
        std::fs::write(&file, serde_json::to_vec(&list).unwrap()).unwrap();
        let mut manifest = Manifest::open(file.clone());
        prop_assert_eq!((manifest.entries.len(), &manifest.problem[..]), (games.len(), ""));
        manifest.save().unwrap();
        prop_assert_eq!(&on_disk(&file), &list);

        let data = std::fs::read(&file).unwrap();
        for damaged in [&data[..cut.index(data.len())], &any] {
            if damaged.iter().all(|b| b.is_ascii_whitespace() || *b == 0x0B) {
                continue; // an empty file is a first install (dk::fs)
            }
            // no last-good copy to go back to
            let dir = TempDir::new();
            let file = dir.join("manifest.json");
            std::fs::write(&file, damaged).unwrap();
            let mut read = Manifest::open(file.clone());
            if read.problem.is_empty() {
                prop_assert_eq!(&read.entries, &manifest.entries, "only its last line end was cut");
            } else {
                prop_assert!(read.save().is_err());
                prop_assert_eq!(std::fs::read(&file).unwrap(), damaged, "kept as it is");
            }
        }
    }
}
