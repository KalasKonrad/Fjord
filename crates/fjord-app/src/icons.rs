// ── fjord-app · icons.rs ─────────────────────────────────────────────────────
//   Tests only: the symbols on Fjord's buttons (buttons.slint, IconText) against the bundled fonts —
//   each is in the font AppState.icon-font names, and AppState.icon-lift is how far above its line's
//   middle that font draws it. A new symbol on a button: add it here.
// ─────────────────────────────────────────────────────────────────────────────
use slint::Global;

const ICONS: &[&str] = &[
    "▶", "⏸", "⏹", "⏮", "⏭", "⏩", "▶▶", "◀", "◀◀", "■", "▲", "▼", "▾", "🔉", "🔊", "⇌", "↺", "⋮",
    "≡", "☾", "♪", "❤", "♥", "✓", "✕", "⛔", "★", "☆", "☰", "💿",
];

fn font(name: &str) -> ttf_parser::Face<'static> {
    let bytes: &[u8] = match name {
        "Adwaita Sans" => include_bytes!("../../../assets/fonts/AdwaitaSans-Regular.ttf"),
        "Noto Sans Math" => include_bytes!("../../../assets/fonts/NotoSansMath-Regular.ttf"),
        "Noto Sans Symbols 2" => {
            include_bytes!("../../../assets/fonts/NotoSansSymbols2-Regular.ttf")
        }
        other => panic!("{other} isn't bundled"),
    };
    ttf_parser::Face::parse(bytes, 0).unwrap()
}

#[test]
fn every_button_symbol_is_centred() {
    i_slint_backend_testing::init_no_event_loop();
    let w = crate::MainWindow::new().unwrap();
    let g = crate::AppState::get(&w);
    let mut wrong = Vec::new();
    for icon in ICONS {
        let name = g.invoke_icon_font((*icon).into());
        let font = font(&name);
        let glyph = icon.chars().next().and_then(|c| font.glyph_index(c));
        let Some(place) = glyph.and_then(|g| font.glyph_bounding_box(g)) else {
            wrong.push(format!("{icon} isn't in {name}"));
            continue;
        };
        let middle = |a: i16, b: i16| (f32::from(a) + f32::from(b)) / 2.0;
        let line = middle(font.ascender(), font.descender());
        let lift = (middle(place.y_min, place.y_max) - line) / f32::from(font.units_per_em());
        let set = g.invoke_icon_lift((*icon).into());
        // 0.02: under half a pixel at the usual sizes.
        if (lift - set).abs() > 0.02 {
            wrong.push(format!("{icon}: {lift:.3}, not {set:.3}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
