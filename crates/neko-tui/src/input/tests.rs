// Tests extracted from `crates/neko-tui/src/input.rs` (lines 276-709) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
#[test]
fn russian_physical_hotkeys_are_normalized() {
    let key = KeyEvent::new(KeyCode::Char('п'), KeyModifiers::NONE);
    assert_eq!(map_key(key, false), Some(Action::Graph));
    let key = KeyEvent::new(KeyCode::Char('З'), KeyModifiers::SHIFT);
    assert_eq!(map_key(key, false), Some(Action::ProfileManager));
    let key = KeyEvent::new(KeyCode::Char('и'), KeyModifiers::NONE);
    assert_eq!(map_key(key, false), Some(Action::Engine));
}

/// crossterm 0.29 reports key-up on Windows (`CHANGELOG.md`, #745), and the interface used to
/// read it as a second press: every key acted twice there while macOS acted once. A release must
/// map to no action, while a press and a held-key repeat must both keep working.
#[test]
fn a_release_is_not_a_binding_and_a_repeat_still_is() {
    let press = KeyEvent::new_with_kind(
        KeyCode::Char('j'),
        KeyModifiers::NONE,
        crossterm::event::KeyEventKind::Press,
    );
    let repeat = KeyEvent::new_with_kind(
        KeyCode::Char('j'),
        KeyModifiers::NONE,
        crossterm::event::KeyEventKind::Repeat,
    );
    let release = KeyEvent::new_with_kind(
        KeyCode::Char('j'),
        KeyModifiers::NONE,
        crossterm::event::KeyEventKind::Release,
    );

    assert_eq!(map_key(press, false), Some(Action::Down));
    assert_eq!(
        map_key(repeat, false),
        Some(Action::Down),
        "a held key still moves the cursor"
    );
    assert_eq!(
        map_key(release, false),
        None,
        "key-up is the other half of the press, not another one"
    );
    assert!(
        !is_actionable(&release),
        "the predicate is the gate both entry points use"
    );
}

#[test]
fn f2_submits_a_modal_without_needing_a_modifier() {
    // Ctrl+Enter is unreliable across terminals (the modifier is routinely dropped), so F2 is
    // the guaranteed-to-work alternate submit binding. It must only fire inside a modal.
    let key = KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE);
    assert_eq!(map_key(key, true), Some(Action::Submit));
    assert_ne!(map_key(key, false), Some(Action::Submit));
}

#[test]
fn enter_modifiers_split_between_reset_and_aux() {
    // Р1 of `zapret-aux-scoping-implementation-plan.md`: `Shift+Enter` became the reset key, so
    // the AUX toggle had to keep `+` and `Alt+Enter` — otherwise it would have lost both of its
    // keys to one decision. This is the regression guard for that trade, and it exists because
    // the failure it prevents is silent: an AUX toggle with no key left still compiles.
    let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(map_key(shift_enter, false), Some(Action::ResetRuntime));

    // `\` is the half of the binding that always arrives. Most terminals drop the modifier on
    // Enter and deliver a bare `Enter` (the note above), so in such a terminal this is the only
    // reset key the user has — it is not a convenience alias.
    let backslash = KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::NONE);
    assert_eq!(map_key(backslash, false), Some(Action::ResetRuntime));

    // The AUX toggle's two remaining keys, checked together so that "it still has one" cannot
    // pass as "it is fine".
    let alt_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT);
    assert_eq!(map_key(alt_enter, false), Some(Action::ToggleAux));
    let plus = KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE);
    assert_eq!(map_key(plus, false), Some(Action::ToggleAux));

    // A bare Enter is still the two-step select/connect toggle and it is *not* a reset. That is
    // the whole point of the split: the most-pressed key in the interface must not be able to
    // stop a plane, whatever the cursor is on.
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(map_key(enter, false), Some(Action::SelectConnect));
    let space = KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE);
    assert_eq!(map_key(space, false), Some(Action::SelectConnect));
}

#[test]
fn shifted_aux_digits_accept_both_terminal_encodings() {
    // One terminal reports the shifted glyph; another preserves the digit and adds SHIFT. Both
    // are the same physical action, regardless of keyboard layout or the Kitty protocol.
    for (glyph, slot) in [
        ('!', 1),
        ('@', 2),
        ('#', 3),
        ('$', 4),
        ('%', 5),
        ('^', 6),
        ('&', 7),
        ('*', 8),
        ('(', 9),
    ] {
        let event = KeyEvent::new(KeyCode::Char(glyph), KeyModifiers::SHIFT);
        assert_eq!(map_key(event, false), Some(Action::ToggleAuxPinned(slot)));
    }
    for slot in 1_u8..=9 {
        let event = KeyEvent::new(KeyCode::Char(char::from(b'0' + slot)), KeyModifiers::SHIFT);
        assert_eq!(
            map_key(event, false),
            Some(Action::ToggleAuxPinned(slot)),
            "a terminal can preserve the digit and report SHIFT separately"
        );
    }
    let unshifted = KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE);
    assert_eq!(map_key(unshifted, false), Some(Action::Sort(1)));
}

#[test]
fn both_reset_keys_are_in_the_footer_registry() {
    // Handbook §15.12: one registry is the source for input handling, help and the footer. A key
    // that exists only in `map_key` is invisible in the interface — and that matters most for
    // `\`, because the terminal that needs it is exactly the one where `Shift+Enter` never
    // arrives, so the user has no other way to learn it exists.
    for label in ["shift+enter", "\\"] {
        let binding = crate::action::bindings()
            .find(|binding| binding.key == label)
            .unwrap_or_else(|| panic!("{label} is not in the binding registry"));
        assert_eq!(
            binding.action,
            Action::ResetRuntime,
            "{label} is registered against the wrong action"
        );
        assert!(
            binding.footer,
            "{label} is registered but hidden from the footer"
        );
    }
}

/// The footer is filled left to right until the terminal runs out of width, so its order **is**
/// its priority. Two facts are pinned here, and they are one change seen from two sides: the `m`
/// window's hint now holds the visible slot `\ reset all` used to occupy, and both reset keys
/// moved to the tail of the registry, where a narrow footer never reaches them.
///
/// `\ reset all` is the least likely thing someone hunts for while reading the footer — it stops
/// every plane after a confirmation — while `m` is a window the user opens *while* reading the
/// screen. That is the whole argument for the swap, and the demotion is one of **position**: both
/// keys stay registered with `footer = true`, so the help screen still lists them and a wide
/// terminal still shows them (see the test above for why `\` must be advertised at all).
#[test]
fn the_connections_hint_precedes_the_reset_keys_in_the_footer() {
    let footer: Vec<&str> = crate::action::bindings()
        .filter(|binding| binding.footer)
        .map(|binding| binding.key)
        .collect();
    let position = |key: &str| {
        footer
            .iter()
            .position(|candidate| *candidate == key)
            .unwrap_or_else(|| panic!("{key} is not a footer row: {footer:?}"))
    };

    let pipes = position("m");
    assert!(pipes < 8, "`m` is in the visible head: {footer:?}");
    assert!(
        pipes < position("shift+enter"),
        "`m` comes before the reset keys: {footer:?}"
    );
    assert!(
        position("shift+enter") < position("\\"),
        "`shift+enter` is the form to read first: {footer:?}"
    );

    // The two reset rows close the registry itself. `BINDINGS` rather than `bindings()` because
    // the gated `w` row is appended after the array, which is a property of the `cfg` join and
    // not of this order.
    let tail: Vec<&str> = crate::action::BINDINGS
        .iter()
        .rev()
        .take(2)
        .map(|binding| binding.key)
        .collect();
    assert_eq!(tail, ["\\", "shift+enter"], "the reset keys are last");

    // And the label is the short name the maintainer asked for: the window's own title carries
    // the long form ("Active connections / live flows"), so the footer does not repeat it.
    let connections = crate::action::bindings()
        .find(|binding| binding.action == Action::Connections)
        .expect("the `m` window is registered");
    assert_eq!(connections.label, "pipes");
    assert_eq!(connections.key, "m");
}

/// The group has one WARP control; the former uppercase catalogue key is deliberately absent
/// (`ADR-0116`).
#[test]
fn only_the_lowercase_warp_group_key_is_registered() {
    let lower = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE);
    assert_eq!(map_key(lower, false), Some(Action::WarpGroup));
    let russian_lower = KeyEvent::new(KeyCode::Char('ц'), KeyModifiers::NONE);
    assert_eq!(map_key(russian_lower, false), Some(Action::WarpGroup));
    for key in [
        KeyEvent::new(KeyCode::Char('W'), KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Char('Ц'), KeyModifiers::SHIFT),
    ] {
        assert_eq!(map_key(key, false), None, "uppercase W has no modal");
    }

    let binding = crate::action::bindings()
        .find(|binding| binding.key == "w")
        .expect("the group key is registered");
    assert_eq!(binding.action, Action::WarpGroup);
    assert!(
        binding.footer,
        "the WARP group key is visible in the footer"
    );
    assert!(
        crate::action::bindings().all(|binding| binding.key != "W"),
        "the obsolete catalogue key is absent from help and footer"
    );
}

/// `t` means TUN, in the `WARP` group as everywhere else (`ADR-0110` decision 1).
///
/// It used to be pinned to a `T` sweep beside it. Since `ADR-0112` there is no WARP-only key in the
/// group at all — the group's keys are the ordinary ones — so what is left to hold is the single
/// fact that made the sweep move in the first place, and it is worth holding on its own: the group
/// is the one place a WARP node can hold the Primary, which is exactly the case where TUN has to
/// be reachable.
#[test]
fn tun_is_t_in_the_warp_group_too() {
    let lower = KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE);
    assert_eq!(
        map_key(lower, false),
        Some(Action::Tun),
        "`t` is TUN on every row, including a WARP one"
    );
    // The Russian layout's `е` is the same physical key as `t`, and `normalize_russian_layout` is
    // what keeps TUN reachable when the user has that layout active.
    let russian = KeyEvent::new(KeyCode::Char('е'), KeyModifiers::NONE);
    assert_eq!(map_key(russian, false), Some(Action::Tun));
}

/// `shift+t` is the AUX TUN gesture, and it must not collide with `t` (`ADR-0169`).
///
/// Checked as a pair, because the failure that matters is not "the new key is missing" — that
/// would be caught by any assertion — but "the new key took `t`'s meaning", which would leave the
/// plain TUN toggle unreachable while the footer still advertised it.
#[test]
fn shift_t_is_the_aux_tun_and_t_stays_the_plane() {
    let lower = KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE);
    assert_eq!(map_key(lower, false), Some(Action::Tun));
    let upper = KeyEvent::new(KeyCode::Char('T'), KeyModifiers::SHIFT);
    assert_eq!(map_key(upper, false), Some(Action::TunAux));
    // The Russian layout's `Е` is the same physical key as `shift+t`, and
    // `normalize_russian_layout` is what keeps the gesture reachable on that layout — the same
    // argument `tun_is_t_in_the_warp_group_too` makes for the lowercase form.
    let russian = KeyEvent::new(KeyCode::Char('Е'), KeyModifiers::NONE);
    assert_eq!(map_key(russian, false), Some(Action::TunAux));
}

/// `shift+o` is the AUX system-proxy gesture and must not collide with `o` (`ADR-0200`).
///
/// Checked as a pair for the reason `shift_t_is_the_aux_tun_and_t_stays_the_plane` is: the
/// failure that matters is not a missing key — any assertion catches that — but a new key that
/// took `o`'s meaning, which would leave the Primary dial unreachable while the footer still
/// advertised it.
#[test]
fn shift_o_is_the_aux_proxy_and_o_stays_the_primary() {
    let lower = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE);
    assert_eq!(map_key(lower, false), Some(Action::SystemProxy));
    let upper = KeyEvent::new(KeyCode::Char('O'), KeyModifiers::SHIFT);
    assert_eq!(map_key(upper, false), Some(Action::SystemProxyAux));
    // The Russian layout's `Щ` is the same physical key as `shift+o`.
    let russian = KeyEvent::new(KeyCode::Char('Щ'), KeyModifiers::NONE);
    assert_eq!(map_key(russian, false), Some(Action::SystemProxyAux));
}

#[test]
fn the_two_subsystem_keys_are_distinct() {
    // `z` and `shift+h` are two subsystems the header draws side by side — the zapret raw tier
    // and the DNS resolver — so a mapping that collapsed either would make one of them
    // unreachable while the header still advertised it. Checked together so that "one of them
    // works" cannot pass as "both work".
    let lower = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE);
    assert_eq!(map_key(lower, false), Some(Action::Zapret));
    let upper = KeyEvent::new(KeyCode::Char('H'), KeyModifiers::SHIFT);
    assert_eq!(map_key(upper, false), Some(Action::Dns));

    // The Russian layout's uppercase `Р` is the same physical key as `H`, and
    // `normalize_russian_layout` is what keeps the DNS toggle reachable when the user has that
    // layout active — the same courtesy the other hotkeys get.
    let russian = KeyEvent::new(KeyCode::Char('Р'), KeyModifiers::SHIFT);
    assert_eq!(map_key(russian, false), Some(Action::Dns));

    // And the binding registry has it, so the footer and the help screen can name it.
    let binding = crate::action::bindings()
        .find(|binding| binding.action == Action::Dns)
        .expect("Action::Dns is not in the binding registry");
    assert_eq!(binding.key, "shift+h");
    assert!(binding.footer, "the DNS toggle is hidden from the footer");
}

/// `F` and `f` are the snapshot keys, in both layouts (snapshot handbook §13.1).
///
/// Four facts together, because each alone would pass on a wrong binding: the uppercase form
/// saves, the lowercase one restores, the Russian layout's `А`/`а` are the same physical keys,
/// and the registry carries both rows so help lists them. The last assertion is what keeps `f`
/// from being a key that exists without being documented — the failure
/// `both_reset_keys_are_in_the_footer_registry` guards for the reset keys.
// The name is the handbook's own (§16.6), and it spells the two keys it pins; renaming it to
// satisfy the lint would break the test's correspondence with the document.
#[allow(non_snake_case)]
#[test]
fn f_and_F_map_to_layer_actions_russian_too() {
    let upper = KeyEvent::new(KeyCode::Char('F'), KeyModifiers::SHIFT);
    assert_eq!(map_key(upper, false), Some(Action::LayerCapture));
    let lower = KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE);
    assert_eq!(map_key(lower, false), Some(Action::LayerRestore));
    // The Russian layout: `А` is the physical key of `F` and `а` of `f` — the mapping
    // `normalize_russian_layout` already carries, and the one the handbook names in §13.1.
    let russian_upper = KeyEvent::new(KeyCode::Char('А'), KeyModifiers::SHIFT);
    assert_eq!(map_key(russian_upper, false), Some(Action::LayerCapture));
    let russian_lower = KeyEvent::new(KeyCode::Char('а'), KeyModifiers::NONE);
    assert_eq!(map_key(russian_lower, false), Some(Action::LayerRestore));

    for action in [Action::LayerCapture, Action::LayerRestore] {
        let binding = crate::action::bindings()
            .find(|binding| binding.action == action)
            .unwrap_or_else(|| panic!("{action:?} is not in the binding registry"));
        assert!(binding.footer || action == Action::LayerRestore);
    }
    // Only the save half is a footer row: the restore half's hint is the pinned second-line
    // button (§13.2), and advertising one key twice on one screen is noise.
    let restore = crate::action::bindings()
        .find(|binding| binding.action == Action::LayerRestore)
        .expect("registered");
    assert_eq!(restore.key, "f");
    assert!(!restore.footer);
}

/// `n` opens Share, in both layouts, and the shifted neighbour still means New group (`D-01`).
///
/// The four facts are checked together because each alone would pass on a wrong binding: the plain
/// key is the Share key, the Russian `т` is the same physical key, `Shift+N` is untouched — the
/// handbook rejected `c` precisely because its shifted neighbour changes the plan, and this
/// asserts the chosen key does not have that problem — and the registry carries the row, so the
/// help screen lists it.
///
/// The last assertion is the one the handbook makes explicitly (`D-01`, `footer = false`): the main
/// footer is the list of things a *row* acts on, and the Share hint lives in the `m` window's own
/// footer. A key registered but hidden from both would be a key nobody can learn.
#[test]
fn n_opens_share_in_both_layouts_and_the_shifted_neighbour_is_untouched() {
    let plain = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE);
    assert_eq!(map_key(plain, false), Some(Action::Share));
    let russian = KeyEvent::new(KeyCode::Char('т'), KeyModifiers::NONE);
    assert_eq!(map_key(russian, false), Some(Action::Share));

    let shifted = KeyEvent::new(KeyCode::Char('N'), KeyModifiers::SHIFT);
    assert_eq!(
        map_key(shifted, false),
        Some(Action::NewGroup),
        "Shift+N still creates a group"
    );

    let binding = crate::action::bindings()
        .find(|binding| binding.action == Action::Share)
        .expect("Action::Share is not in the binding registry");
    assert_eq!(binding.key, "n");
    assert_eq!(binding.context, crate::action::HotkeyContext::Global);
    assert!(
        !binding.footer,
        "the Share key is advertised in the `m` window's footer, not the main one"
    );
}

/// The modal command keys normalise, and the text fields do not (`D-18`, `R-10`).
///
/// Two halves of one rule, asserted together because either alone is the failure mode the decision
/// names: `normalized_code` turns the Russian letters of the Share and Connections command keys
/// into their Latin counterparts, while `map_key` — which the *global* hotkeys go through — is a
/// different path from the raw `KeyEvent` a text field's editor reads. A modal that normalised
/// everything would break Cyrillic input, which is why this is a per-key function rather than a
/// pass over the event.
#[test]
fn the_modal_command_keys_normalise_and_text_input_keeps_its_characters() {
    for (russian, latin) in [('н', 'y'), ('к', 'r'), ('т', 'n')] {
        assert_eq!(
            normalized_code(KeyCode::Char(russian)),
            KeyCode::Char(latin),
            "{russian} is the physical key of {latin}"
        );
    }
    // A key with no Latin counterpart is left alone rather than dropped: the editor must receive
    // the character the user typed.
    assert_eq!(normalized_code(KeyCode::Char('ю')), KeyCode::Char('ю'));
    // And the non-character keys are untouched, so `Tab` and `Esc` mean the same in every layout.
    assert_eq!(normalized_code(KeyCode::Tab), KeyCode::Tab);
    assert_eq!(normalized_code(KeyCode::Esc), KeyCode::Esc);
}

/// `Shift+C` toggles chain intent, in both layouts, and plain `c` stays free (`CD-17`, §7.1).
///
/// The four facts are checked together because each one alone would pass on a wrong binding: the
/// uppercase form is the key, the Russian uppercase `С` is the same physical key, the unshifted
/// `c` must stay unbound (the handbook's §7.1 row says so explicitly, and the only `c` this table
/// has ever answered is `Ctrl+C`), and the registry has to carry the row or the key exists without
/// being advertised — the same failure `both_reset_keys_are_in_the_footer_registry` guards.
#[test]
fn chain_is_shift_c_in_both_layouts_and_plain_c_stays_free() {
    let upper = KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT);
    assert_eq!(map_key(upper, false), Some(Action::Chain));

    // The Russian layout's uppercase `С` is the same physical key as `C`.
    let russian = KeyEvent::new(KeyCode::Char('С'), KeyModifiers::SHIFT);
    assert_eq!(map_key(russian, false), Some(Action::Chain));

    let plain = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE);
    assert_eq!(map_key(plain, false), None, "plain `c` has no binding");
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(map_key(ctrl_c, false), Some(Action::Quit));

    let binding = crate::action::bindings()
        .find(|binding| binding.action == Action::Chain)
        .expect("Action::Chain is not in the binding registry");
    assert_eq!(binding.key, "shift+c");
    assert!(binding.footer, "the chain key is hidden from the footer");
}
