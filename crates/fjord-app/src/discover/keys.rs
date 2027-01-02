// ── fjord-app · discover/keys.rs ─────────────────────────────────────────────
//   discover_popup_options / open_discover_popup / handle_key_discover_popup  filter popups: single-
//                              select lists (Type/Sort/Rating/Year) and multi-select chips (Genre/
//                              Provider, Confirm toggles without closing); mouse picks go through the
//                              same function (discover-popup-confirm)
//   handle_key_discover_filter_bar  Left/Right over the pills (last_pill: Clear only with a filter
//                              set), on to the sidebar left and the search field right; Down → enter_content
//                              (the landing rows or the results; stays where there's nothing), Confirm opens the
//                              pill's popup; mouse via discover-filter-bar-confirm
//   handle_key                 Discover grid: the Retry button while discover-retry-focused and shown
//                              (Enter retries, Left/Back → sidebar, Up → the filters; unit-tested); fs<0 sidebar (Up/Down tabs, Right enters), fs>=0 grid with
//                              LibraryGrid's 2D math; Left at col 0 / Back → sidebar; C → context menu
//   focused_card               the title under the cursor (Menu key + its key hint)
//   handle_key_landing         landing rows; the Coming Up row's calendar card (id "") opens the calendar
//   existing_zones / zone_focus_reset / handle_key_request_detail  RequestDetailScreen: back → button row
//                              → storyline → cast (existing zones only — AppState.request-detail-zones);
//                              Left from the first button → Back, Right from Back → the first button
//   existing_detail_btn_slots  button-row slots: 0=Request 1=Trailer 2=⋮ More 3=Watchlist 4=Blocklist;
//                              Left/Right within existing slots (AppState.request-detail-buttons)
//   existing_option_zones / option_zone_focus_reset / handle_key_request_options  Request Options modal:
//                              Quality → profile → tags → seasons → Cancel/Request
//                              (AppState.request-options-zones)
//   set_quality                swap in the other tier's pre-fetched tags/profiles (keyboard and the 2K/4K
//                              buttons both use it)
// ─────────────────────────────────────────────────────────────────────────────
use super::*;

// ── Keyboard: Discover filter bar + popups ──────────────────────────────────
// Discover's 4th keyboard mechanism, next to the search field's raw pre-dispatch,
// fs<0 sidebar and fs>=0 grid/landing. Two states: `discover-filter-bar-active` (no
// popup — Left/Right move the pill cursor, Enter applies, like the library sort bar)
// and `discover-popup-open` (captures ALL input, like Settings' `settings-dropdown-open`,
// built here because `SettingsDropdown` has no keyboard path of its own).

fn discover_popup_options(kind: &str) -> Vec<&'static str> {
    match kind {
        "type" => vec!["All", "Movies", "TV"],
        "sort" => SORT_KEYS.iter().map(|(_, d)| *d).collect(),
        "rating" => RATING_BUCKETS.iter().map(|(d, _)| *d).collect(),
        "year" => YEAR_BUCKETS.iter().map(|(d, _)| *d).collect(),
        _ => Vec::new(),
    }
}

/// Opens a popup with the cursor pre-set to the currently active value's
/// index — same "cursor starts on the current selection" convention
/// `SettingsDropdown`'s own popup already uses. Genre/Provider (multi-
/// select chip strips, not a single current value) just start at 0.
fn open_discover_popup(g: &AppState, kind: &'static str) {
    let cursor = match kind {
        "genre" | "provider" => 0,
        _ => {
            let current = match kind {
                "type" => g.get_discover_filter_type_desc(),
                "sort" => g.get_discover_filter_sort_desc(),
                "rating" => g.get_discover_filter_rating_desc(),
                "year" => g.get_discover_filter_year_desc(),
                _ => Default::default(),
            };
            discover_popup_options(kind)
                .iter()
                .position(|&d| d == current.as_str())
                .unwrap_or(0)
        }
    };
    g.set_discover_popup_cursor(cursor as i32);
    g.set_discover_popup_open(kind.into());
}

/// `discover-popup-open != ""` — captures all input. Type/Sort/Rating/Year
/// are single-value lists (Up/Down move the cursor, Confirm applies +
/// closes); Genre/Provider are multi-select chip strips (Left/Right move
/// the cursor, Confirm toggles the chip at the cursor WITHOUT closing —
/// same "stays open for further toggling" shape `RequestOptionsOverlay`'s
/// own tag chips already use).
pub(crate) fn handle_key_discover_popup(action: &Action, g: &AppState) -> bool {
    let kind = g.get_discover_popup_open().to_string();
    match kind.as_str() {
        "type" | "sort" | "rating" | "year" => {
            let options = discover_popup_options(&kind);
            match action {
                Action::Up => {
                    let c = g.get_discover_popup_cursor();
                    if c > 0 {
                        g.set_discover_popup_cursor(c - 1);
                    }
                    true
                }
                Action::Down => {
                    let c = g.get_discover_popup_cursor();
                    if (c as usize) + 1 < options.len() {
                        g.set_discover_popup_cursor(c + 1);
                    }
                    true
                }
                Action::Confirm => {
                    let desc: slint::SharedString = options
                        .get(g.get_discover_popup_cursor() as usize)
                        .copied()
                        .unwrap_or("")
                        .into();
                    match kind.as_str() {
                        "type" => g.invoke_discover_filter_type_selected(desc),
                        "sort" => g.invoke_discover_filter_sort_selected(desc),
                        "rating" => g.invoke_discover_filter_rating_selected(desc),
                        "year" => g.invoke_discover_filter_year_selected(desc),
                        _ => {}
                    }
                    g.set_discover_popup_open("".into());
                    true
                }
                Action::Back => {
                    g.set_discover_popup_open("".into());
                    true
                }
                _ => true,
            }
        }
        "genre" | "provider" => {
            let count = if kind == "genre" {
                g.get_discover_filter_genres().row_count()
            } else {
                g.get_discover_filter_providers().row_count()
            } as i32;
            match action {
                Action::Left => {
                    let c = g.get_discover_popup_cursor();
                    if c > 0 {
                        g.set_discover_popup_cursor(c - 1);
                    }
                    true
                }
                Action::Right => {
                    let c = g.get_discover_popup_cursor();
                    if c + 1 < count {
                        g.set_discover_popup_cursor(c + 1);
                    }
                    true
                }
                Action::Confirm => {
                    let c = g.get_discover_popup_cursor();
                    if kind == "genre" {
                        g.invoke_discover_filter_genre_toggle(c);
                    } else {
                        g.invoke_discover_filter_provider_toggle(c);
                    }
                    true // stays open — multi-select
                }
                Action::Back => {
                    g.set_discover_popup_open("".into());
                    true
                }
                _ => true,
            }
        }
        _ => false, // popup-open had an unrecognized value — shouldn't happen
    }
}

/// The last pill there is: Clear only with a filter set (discover.slint).
pub(crate) fn last_pill(g: &AppState) -> i32 {
    if g.get_discover_filters_active() {
        6
    } else {
        5
    }
}

/// Down from the top line: the first landing row, or the results. False: there's nothing to go to.
pub(crate) fn enter_content(g: &AppState) -> bool {
    // Filtered-browse (query empty, >=1 filter active) uses the flat discover-results grid, not
    // the landing-row models — same routing as handle_key's own `landing` check.
    if g.get_discover_query().as_str().is_empty() && !g.get_discover_filters_active() {
        if let Some(first) = landing_row_lens(g).iter().position(|&n| n > 0) {
            g.set_focused_section(first as i32);
            g.set_discover_landing_card(0);
        } else if g.get_discover_landing_failed() && g.get_seerr_connected() {
            g.set_discover_retry_focused(true);
        } else {
            return false;
        }
    } else if g.get_discover_results().row_count() > 0 {
        g.set_focused_section(0);
        g.set_discover_focused(0);
        g.set_discover_focused_row(0);
    } else {
        return false;
    }
    true
}

/// `discover-filter-bar-active` (no popup open) — the pill row itself.
/// Pill order: 0=Type 1=Genre 2=Sort 3=Rating 4=Year 5=Provider 6=Clear
/// (matches `discover-filter-bar-focused`'s own doc comment in
/// app_state.slint and `discover.slint`'s left-to-right rendering order).
pub(crate) fn handle_key_discover_filter_bar(action: &Action, g: &AppState) -> bool {
    match action {
        Action::Left => {
            let f = g.get_discover_filter_bar_focused();
            if f > 0 {
                g.set_discover_filter_bar_focused(f - 1);
            } else {
                // The line's start: to the sidebar, as from a row's first card.
                g.set_discover_filter_bar_active(false);
                g.set_focused_section(-1);
            }
            true
        }
        // Past the last filter: the search field beside it.
        Action::Right => {
            let f = g.get_discover_filter_bar_focused();
            if f < last_pill(g) {
                g.set_discover_filter_bar_focused(f + 1);
            } else {
                g.set_discover_filter_bar_active(false);
                g.set_discover_header_focused(true);
            }
            true
        }
        Action::Down => {
            if enter_content(g) {
                g.set_discover_filter_bar_active(false);
            }
            true
        }
        Action::Back => {
            g.set_discover_filter_bar_active(false);
            true
        }
        Action::Confirm => {
            match g.get_discover_filter_bar_focused() {
                0 => open_discover_popup(g, "type"),
                1 => open_discover_popup(g, "genre"),
                2 => open_discover_popup(g, "sort"),
                3 => open_discover_popup(g, "rating"),
                4 => open_discover_popup(g, "year"),
                5 => open_discover_popup(g, "provider"),
                6 => {
                    g.invoke_discover_filter_clear();
                    // Clear is gone with the filters.
                    g.set_discover_filter_bar_focused(0);
                }
                _ => {}
            }
            true
        }
        _ => true,
    }
}

// ── Keyboard: Discover grid (search typing is a raw pre-dispatch in keys.rs) ──
// `focused_section` (fs) is the sidebar/content toggle shared by the dashboard tabs:
// < 0 = sidebar, >= 0 = content. Discover has its own AppMode (a flat grid, not
// dispatch_dashboard's SectionRows), so it keeps that contract itself — including
// with zero results (every first visit), where it's the only way out.
/// The title card under the cursor — what the Menu key (and its key hint) is about: none on the
/// filter bar, a filter popup, Retry, the search field, the sidebar, or the Coming Up row's
/// calendar card (id "").
pub(crate) fn focused_card(g: &AppState) -> Option<CardItem> {
    let fs = usize::try_from(g.get_focused_section()).ok()?;
    if !g.get_discover_popup_open().is_empty()
        || g.get_discover_filter_bar_active()
        || g.get_discover_retry_focused()
        || g.get_discover_header_focused()
    {
        return None;
    }
    if !g.get_discover_query().is_empty() || g.get_discover_filters_active() {
        let f = usize::try_from(g.get_discover_focused()).ok()?;
        return g.get_discover_results().row_data(f);
    }
    let c = g.get_discover_landing_card().max(0) as usize;
    landing_row_get(g, fs)
        .row_data(c)
        .filter(|card| !card.id.is_empty())
}

pub(crate) fn handle_key(action: &Action, g: &AppState) -> bool {
    if !g.get_discover_popup_open().as_str().is_empty() {
        return handle_key_discover_popup(action, g);
    }
    if g.get_discover_filter_bar_active() {
        return handle_key_discover_filter_bar(action, g);
    }

    // "Couldn't reach Seerr" → the Retry button has the keys while focused — and only while it's
    // there: a retry hides it until the rows answer (or it comes back), and the keys go on below.
    if g.get_discover_retry_focused() && !g.get_discover_landing_failed() {
        g.set_discover_retry_focused(false);
    }
    if g.get_discover_retry_focused() {
        match action {
            Action::Confirm => g.invoke_discover_landing_retry(),
            // Back goes where Left goes — to the sidebar.
            Action::Left | Action::Back => g.set_discover_retry_focused(false),
            Action::Up => {
                g.set_discover_retry_focused(false);
                g.set_discover_filter_bar_active(true);
            }
            _ => {}
        }
        return true;
    }

    let fs = g.get_focused_section();
    // Filtered-browse (query empty, >=1 filter active) renders into the same
    // discover-results grid search uses, not the landing-row models — must
    // route through the flat-grid dispatch below, not handle_key_landing.
    let landing = g.get_discover_query().as_str().is_empty() && !g.get_discover_filters_active();

    if fs < 0 {
        // Sidebar-focused: Up/Down cycle sidebar tabs (matches
        // dispatch_dashboard's fs<0 branch exactly — Down does NOT enter the
        // grid, it moves to the next tab); Right and OK enter Discover's own
        // content — the first non-empty landing row when there's no query,
        // the results grid when there is one, the search field if neither
        // has anything to focus yet.
        return match action {
            Action::Up => {
                crate::browse::sidebar_nav(g, -1);
                true
            }
            Action::Down => {
                crate::browse::sidebar_nav(g, 1);
                true
            }
            Action::Right | Action::Confirm => {
                if landing {
                    if let Some(first) = landing_row_lens(g).iter().position(|&n| n > 0) {
                        g.set_focused_section(first as i32);
                        g.set_discover_landing_card(0);
                    } else if g.get_discover_landing_failed() && g.get_seerr_connected() {
                        g.set_discover_retry_focused(true);
                    } else {
                        g.set_discover_header_focused(true);
                    }
                } else if g.get_discover_results().row_count() > 0 {
                    g.set_focused_section(0);
                    g.set_discover_focused(0);
                    g.set_discover_focused_row(0);
                } else {
                    g.set_discover_header_focused(true);
                }
                true
            }
            _ => false,
        };
    }

    if landing {
        return handle_key_landing(action, g, fs);
    }

    let count = g.get_discover_results().row_count() as i32;
    if count == 0 {
        return match action {
            Action::Up => {
                g.set_discover_filter_bar_active(true);
                true
            }
            Action::Back | Action::Left => {
                g.set_focused_section(-1);
                true
            }
            _ => false,
        };
    }
    let cols = g.get_library_cols().max(1);
    match action {
        Action::Left => {
            let f = g.get_discover_focused();
            if f % cols > 0 {
                g.set_discover_focused(f - 1);
            } else if f > 0 {
                let nf = f - 1;
                g.set_discover_focused(nf);
                g.set_discover_focused_row(nf / cols);
            } else {
                g.set_focused_section(-1); // leftmost card, top row — back to sidebar
            }
            true
        }
        Action::Right => {
            let f = g.get_discover_focused();
            if f % cols < cols - 1 && f + 1 < count {
                g.set_discover_focused(f + 1);
            } else if f + 1 < count {
                let nf = f + 1;
                g.set_discover_focused(nf);
                g.set_discover_focused_row(nf / cols);
            }
            true
        }
        Action::Up => {
            let f = g.get_discover_focused();
            if f >= cols {
                let nf = f - cols;
                g.set_discover_focused(nf);
                g.set_discover_focused_row(nf / cols);
            } else {
                g.set_discover_filter_bar_active(true);
            }
            true
        }
        Action::Down => {
            let f = g.get_discover_focused();
            if f + cols < count {
                let nf = f + cols;
                g.set_discover_focused(nf);
                g.set_discover_focused_row(nf / cols);
                true
            } else {
                // At the last row of the currently-loaded results: kick off
                // a fetch of the next search-results page, if one exists
                // (see spawn_discover_search_more — quietly no-ops when
                // there isn't one, one's already in flight, or this isn't
                // a search grid at all). Still returns false either way —
                // this doesn't move focus, so focus_bar_on_down should
                // still get a chance to run for an active player bar.
                allow_autofill();
                g.invoke_discover_load_more();
                false
            }
        }
        Action::Confirm => {
            let f = g.get_discover_focused();
            if f < count
                && let Some(card) = g.get_discover_results().row_data(f as usize)
            {
                let media_type = if card.item_type.as_str() == "DiscoverMovie" {
                    "movie"
                } else {
                    "tv"
                };
                g.invoke_open_discover_item(media_type.into(), card.id);
            }
            true
        }
        Action::OpenContextMenu => {
            if let Some(card) = focused_card(g) {
                g.invoke_open_context_menu_discover(card);
            }
            true
        }
        Action::Back => {
            g.set_focused_section(-1);
            true
        }
        _ => false,
    }
}

/// Landing-row nav (fs 0-4 selects the row; discover-landing-card is the
/// column within it). No column-tracking-per-row-for-scroll needed the way
/// the flat grid needs discover-focused-row — each row is its own
/// independently-scrolling SectionRow (kb-x, same as Home's), so only the
/// row index (fs) and the column within whichever row is focused matter.
fn handle_key_landing(action: &Action, g: &AppState, fs: i32) -> bool {
    let lens = landing_row_lens(g);
    let count = lens[fs as usize];
    match action {
        Action::Left => {
            let c = g.get_discover_landing_card();
            if c > 0 {
                g.set_discover_landing_card(c - 1);
            } else {
                g.set_focused_section(-1);
            }
            true
        }
        Action::Right => {
            let c = g.get_discover_landing_card();
            if c + 1 < count {
                g.set_discover_landing_card(c + 1);
            }
            true
        }
        Action::Up => {
            if fs > 0 {
                let nf = fs - 1;
                g.set_focused_section(nf);
                g.set_discover_landing_card(
                    g.get_discover_landing_card()
                        .min((lens[nf as usize] - 1).max(0)),
                );
            } else {
                g.set_discover_filter_bar_active(true);
            }
            true
        }
        Action::Down => {
            if (fs as usize) + 1 < lens.len() {
                let nf = fs + 1;
                g.set_focused_section(nf);
                g.set_discover_landing_card(
                    g.get_discover_landing_card()
                        .min((lens[nf as usize] - 1).max(0)),
                );
                debug!(
                    "seerr: landing down fs={fs}->{nf} lens={lens:?} card={}",
                    g.get_discover_landing_card()
                );
                true
            } else {
                false // last row — let focus_bar_on_down handle it
            }
        }
        Action::Confirm => {
            let c = g.get_discover_landing_card().max(0);
            let card = landing_row_get(g, fs as usize).row_data(c as usize);
            if let Some(card) = card.filter(|_| c < count) {
                // The Coming Up row's calendar card has no id.
                if card.id.is_empty() {
                    g.invoke_open_calendar();
                    return true;
                }
                let media_type = if card.item_type.as_str() == "DiscoverMovie" {
                    "movie"
                } else {
                    "tv"
                };
                g.invoke_open_discover_item(media_type.into(), card.id);
            }
            true
        }
        Action::OpenContextMenu => {
            if let Some(card) = focused_card(g) {
                g.invoke_open_context_menu_discover(card);
            }
            true
        }
        Action::Back => {
            g.set_focused_section(-1);
            true
        }
        _ => false,
    }
}

// ── Keyboard: Request detail screen ─────────────────────────────────────────

/// Zones below the button row, in vertical order, that exist for the current
/// item — storyline/cast each drop out individually when there's nothing to
/// show. Up/Down between zones (and the button row itself, always zone 0)
/// only ever step to the nearest zone that actually exists. Tags/seasons/4K
/// used to be zones here too, but moved into the Request Options modal
/// (`existing_option_zones`/`handle_key_request_options` below) — the
/// Request button opens that modal instead of exposing every picker inline.
/// AppState.request-detail-zones, built from the conditions request_detail.slint mounts by.
fn existing_zones(g: &AppState) -> Vec<i32> {
    crate::keys::stops(&g.get_request_detail_zones())
}

/// Which of the button row's slots exist for the current item ("gaps are fine",
/// like `existing_zones`/`existing_discover_menu_rows`): 0=Request (a tier still
/// requestable), 1=Trailer (one known to play + yt-dlp), 2=⋮ More (a request
/// exists), 3=Watchlist (always), 4=Blocklist (untouched or blocklisted item +
/// MANAGE_BLOCKLIST). Values are `request-detail-btn-focused` ids — AppState.request-detail-buttons,
/// built from the conditions request_detail.slint mounts the buttons by.
pub(crate) fn existing_detail_btn_slots(g: &AppState) -> Vec<i32> {
    crate::keys::stops(&g.get_request_detail_buttons())
}

fn zone_focus_reset(g: &AppState, zone: i32) {
    if zone == 2 {
        g.set_request_detail_focused_cast(0);
    }
}

/// Vertical flow: Back -> button row (Request) -> storyline (collapsible
/// overview) -> cast row. Each zone's Up-at-top/Down-at-bottom hands off to
/// the nearest neighboring zone that exists for the current item.
pub(crate) fn handle_key_request_detail(action: &Action, g: &AppState) -> bool {
    if g.get_request_detail_back_focused() {
        return match action {
            Action::Confirm | Action::Back => {
                g.set_show_request_detail(false);
                true
            }
            Action::Down => {
                g.set_request_detail_back_focused(false);
                g.set_request_detail_zone(0);
                true
            }
            // Right from Back → the first button (9b: no dead keys at the edges).
            Action::Right => {
                g.set_request_detail_back_focused(false);
                g.set_request_detail_zone(0);
                if let Some(&first) = existing_detail_btn_slots(g).first() {
                    g.set_request_detail_btn_focused(first);
                }
                true
            }
            Action::Up => false, // let focus_bar_on_up handle the mini-player bar
            _ => true,
        };
    }

    let zones = existing_zones(g);
    let zone = g.get_request_detail_zone();
    let zone_pos = zones.iter().position(|&z| z == zone).unwrap_or(0);
    let prev_zone = || zone_pos.checked_sub(1).and_then(|i| zones.get(i)).copied();
    let next_zone = || zones.get(zone_pos + 1).copied();

    match zone {
        // Storyline — Enter toggles expand/collapse, no L/R (single item).
        1 => {
            return match action {
                Action::Confirm => {
                    g.set_request_detail_overview_expanded(
                        !g.get_request_detail_overview_expanded(),
                    );
                    true
                }
                Action::Up => {
                    g.set_request_detail_back_focused(true);
                    true
                }
                Action::Down => {
                    if let Some(next) = next_zone() {
                        g.set_request_detail_zone(next);
                        zone_focus_reset(g, next);
                    }
                    true
                }
                Action::Back => {
                    g.set_show_request_detail(false);
                    true
                }
                _ => true,
            };
        }
        // Cast & Crew row — L/R scroll, Enter opens the person (the same callback as the
        // mouse click in request_detail.slint).
        2 => {
            let count = g.get_request_detail_cast().row_count() as i32;
            return match action {
                Action::Left => {
                    let f = g.get_request_detail_focused_cast();
                    if f > 0 {
                        g.set_request_detail_focused_cast(f - 1);
                    }
                    true
                }
                Action::Right => {
                    let f = g.get_request_detail_focused_cast();
                    if f + 1 < count {
                        g.set_request_detail_focused_cast(f + 1);
                    }
                    true
                }
                Action::Confirm => {
                    let f = g.get_request_detail_focused_cast() as usize;
                    if let Some(member) = g.get_request_detail_cast().row_data(f) {
                        g.invoke_open_discover_person(member.id, member.name);
                    }
                    true
                }
                Action::Up => {
                    g.set_request_detail_focused_cast(-1);
                    match prev_zone() {
                        Some(prev) => g.set_request_detail_zone(prev),
                        None => g.set_request_detail_back_focused(true),
                    }
                    true
                }
                Action::Down => {
                    if let Some(next) = next_zone() {
                        g.set_request_detail_focused_cast(-1);
                        g.set_request_detail_zone(next);
                        zone_focus_reset(g, next);
                    }
                    true
                }
                Action::Back => {
                    g.set_show_request_detail(false);
                    true
                }
                _ => true,
            };
        }
        _ => {} // zone 0 falls through to the button row below
    }

    // Zone 0: Request button (visible while at least one tier is still
    // requestable) + up to two tier-status pills (non-interactive) + an
    // independent Trailer button (Watch Trailer is unrelated to request
    // status — see request-detail-trailer-url's own doc comment) + ⋮ More
    // (only once a request exists). Confirm on Request opens the Request
    // Options modal rather than submitting directly; 4K/tags/seasons are
    // configured there, not on this page.
    let slots = existing_detail_btn_slots(g);
    // Clamp request-detail-btn-focused to an existing slot on every zone-0 key press
    // (not only on entry), so any transition self-corrects.
    if !slots.contains(&g.get_request_detail_btn_focused()) {
        g.set_request_detail_btn_focused(slots.first().copied().unwrap_or(0));
    }
    let btn_focused = g.get_request_detail_btn_focused();
    let slot_pos = slots.iter().position(|&s| s == btn_focused).unwrap_or(0);
    match action {
        Action::Up => {
            g.set_request_detail_back_focused(true);
            true
        }
        Action::Down => {
            if let Some(next) = next_zone() {
                g.set_request_detail_zone(next);
                zone_focus_reset(g, next);
            }
            true
        }
        Action::Left => match slot_pos.checked_sub(1).and_then(|i| slots.get(i)) {
            Some(&prev) => {
                g.set_request_detail_btn_focused(prev);
                true
            }
            // Left from the first button → Back (like Series/Season — Back sits top-left).
            None => {
                g.set_request_detail_back_focused(true);
                true
            }
        },
        Action::Right => match slots.get(slot_pos + 1) {
            Some(&next) => {
                g.set_request_detail_btn_focused(next);
                true
            }
            None => false,
        },
        Action::Confirm => {
            match btn_focused {
                0 => g.invoke_open_request_options(),
                1 => g.invoke_play_trailer(),
                2 => g.invoke_open_discover_menu_from_detail(),
                // Slot 3 (Watchlist) on Enter, like its mouse `clicked` in request_detail.slint.
                3 => g.invoke_request_detail_toggle_watchlist(),
                4 => g.invoke_request_detail_toggle_blocklist(),
                _ => {}
            }
            true
        }
        Action::Back => {
            g.set_show_request_detail(false);
            true
        }
        _ => false,
    }
}

// ── Keyboard: Request Options modal ─────────────────────────────────────────

/// Zones inside the modal, in vertical order, that exist for the current
/// item: 0=Quality (2K/4K, always — every requestable item can ask for 4K),
/// 1=profile row (if any configured), 2=tags row (if any configured),
/// 3=seasons row (if any, TV only), 4=confirm row (always, Cancel/Request) —
/// AppState.request-options-zones (Quality is hidden while editing).
/// Same skip-absent-zones array-position navigation idiom as `existing_zones`
/// above — a distinct numbering scheme, not a continuation of it, since this
/// is an independent vertical flow inside its own modal.
pub(crate) fn existing_option_zones(g: &AppState) -> Vec<i32> {
    crate::keys::stops(&g.get_request_options_zones())
}

fn option_zone_focus_reset(g: &AppState, zone: i32) {
    match zone {
        1 => g.set_request_detail_focused_profile(0),
        2 => g.set_request_detail_focused_tag(0),
        3 => g.set_request_detail_focused_season(0),
        _ => {}
    }
}

/// Sets the Quality toggle, swapping in the other tier's pre-fetched
/// tags/profiles/selected-profile-id when the value actually changes —
/// both tiers were fetched up front by `open_discover_item`
/// (`available_request_options_both_tiers`), so this is instant with no
/// network call and no race on rapid toggling. Selections travel with
/// whichever set they belong to (swapped, not reset), so toggling away and
/// back preserves what was picked on each tier. Shared by both the keyboard
/// handler below and the Slint `request-detail-set-quality` callback the
/// 2K/4K buttons' mouse clicks go through.
pub(crate) fn set_quality(g: &AppState, want_4k: bool) {
    if g.get_request_detail_want_4k() == want_4k {
        return;
    }
    let tags = g.get_request_detail_tags();
    g.set_request_detail_tags(g.get_request_detail_tags_alt());
    g.set_request_detail_tags_alt(tags);

    let profiles = g.get_request_detail_profiles();
    g.set_request_detail_profiles(g.get_request_detail_profiles_alt());
    g.set_request_detail_profiles_alt(profiles);

    let selected_profile_id = g.get_request_detail_selected_profile_id();
    g.set_request_detail_selected_profile_id(g.get_request_detail_selected_profile_id_alt());
    g.set_request_detail_selected_profile_id_alt(selected_profile_id);

    g.set_request_detail_focused_tag(0);
    g.set_request_detail_focused_profile(0);
    g.set_request_detail_want_4k(want_4k);
}

/// Back/Escape closes the modal (Cancel) from any zone. Otherwise: Quality
/// row -> profile row -> tags row -> seasons row -> confirm row
/// (Cancel/Request), Up/Down stepping to the nearest zone that exists for
/// this item.
pub(crate) fn handle_key_request_options(action: &Action, g: &AppState) -> bool {
    if matches!(action, Action::Back) {
        g.set_show_request_options(false);
        return true;
    }

    let zones = existing_option_zones(g);
    let zone = g.get_request_options_zone();
    let zone_pos = zones.iter().position(|&z| z == zone).unwrap_or(0);
    let prev_zone = || zone_pos.checked_sub(1).and_then(|i| zones.get(i)).copied();
    let next_zone = || zones.get(zone_pos + 1).copied();

    match zone {
        // Quality (2K/4K) pair, not a single on/off toggle — Left/Right pick
        // the value directly rather than moving a separate cursor, since the
        // selected button already IS the keyboard position (no Confirm step
        // needed on top of it).
        0 => match action {
            Action::Left => {
                set_quality(g, false);
                true
            }
            Action::Right => {
                set_quality(g, true);
                true
            }
            Action::Down => {
                if let Some(next) = next_zone() {
                    g.set_request_options_zone(next);
                    option_zone_focus_reset(g, next);
                }
                true
            }
            _ => true, // Up absorbed — already the top zone
        },
        // Quality profile row (radio-select) — L/R scroll the cursor, Enter
        // selects the profile under it (replacing, not toggling like tags).
        1 => {
            let count = g.get_request_detail_profiles().row_count() as i32;
            match action {
                Action::Left => {
                    let f = g.get_request_detail_focused_profile();
                    if f > 0 {
                        g.set_request_detail_focused_profile(f - 1);
                    }
                    true
                }
                Action::Right => {
                    let f = g.get_request_detail_focused_profile();
                    if f + 1 < count {
                        g.set_request_detail_focused_profile(f + 1);
                    }
                    true
                }
                Action::Confirm => {
                    let idx = g.get_request_detail_focused_profile();
                    if let Some(p) = g.get_request_detail_profiles().row_data(idx as usize) {
                        g.set_request_detail_selected_profile_id(p.id);
                    }
                    true
                }
                Action::Up => {
                    if let Some(prev) = prev_zone() {
                        g.set_request_options_zone(prev);
                    }
                    true
                }
                Action::Down => {
                    if let Some(next) = next_zone() {
                        g.set_request_options_zone(next);
                        option_zone_focus_reset(g, next);
                    }
                    true
                }
                _ => true,
            }
        }
        2 => {
            let count = g.get_request_detail_tags().row_count() as i32;
            match action {
                Action::Left => {
                    let f = g.get_request_detail_focused_tag();
                    if f > 0 {
                        g.set_request_detail_focused_tag(f - 1);
                    }
                    true
                }
                Action::Right => {
                    let f = g.get_request_detail_focused_tag();
                    if f + 1 < count {
                        g.set_request_detail_focused_tag(f + 1);
                    }
                    true
                }
                Action::Confirm => {
                    g.invoke_request_detail_toggle_tag(g.get_request_detail_focused_tag());
                    true
                }
                Action::Up => {
                    if let Some(prev) = prev_zone() {
                        g.set_request_options_zone(prev);
                    }
                    true
                }
                Action::Down => {
                    if let Some(next) = next_zone() {
                        g.set_request_options_zone(next);
                        option_zone_focus_reset(g, next);
                    }
                    true
                }
                _ => true,
            }
        }
        3 => {
            let count = g.get_request_detail_seasons().row_count() as i32;
            match action {
                Action::Left => {
                    let f = g.get_request_detail_focused_season();
                    if f > 0 {
                        g.set_request_detail_focused_season(f - 1);
                    }
                    true
                }
                Action::Right => {
                    let f = g.get_request_detail_focused_season();
                    if f + 1 < count {
                        g.set_request_detail_focused_season(f + 1);
                    }
                    true
                }
                Action::Confirm => {
                    g.invoke_request_detail_toggle_season(g.get_request_detail_focused_season());
                    true
                }
                Action::Up => {
                    if let Some(prev) = prev_zone() {
                        g.set_request_options_zone(prev);
                    }
                    true
                }
                Action::Down => {
                    if let Some(next) = next_zone() {
                        g.set_request_options_zone(next);
                    }
                    true
                }
                _ => true,
            }
        }
        _ => match action {
            // Confirm row: Left/Right toggle Cancel/Request, Enter activates
            // whichever is focused. Request submits and closes; Cancel just closes.
            Action::Left => {
                g.set_request_options_confirm_focused(0);
                true
            }
            Action::Right => {
                g.set_request_options_confirm_focused(1);
                true
            }
            Action::Up => {
                if let Some(prev) = prev_zone() {
                    g.set_request_options_zone(prev);
                }
                true
            }
            Action::Confirm => {
                let submit = g.get_request_options_confirm_focused() == 1;
                g.set_show_request_options(false);
                if submit {
                    g.invoke_request_detail_request();
                }
                true
            }
            _ => true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Couldn't reach Seerr": Back leaves the Retry button like Left; once the button is gone (a
    /// retry running) the keys go on as usual; a flag left set doesn't take the sidebar's
    /// highlight on another tab (left Discover with the mouse).
    #[test]
    fn retry_focus_follows_the_button() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        g.set_active_nav(6);
        g.set_focused_section(-1);
        g.set_discover_landing_failed(true);
        g.set_discover_retry_focused(true);
        assert!(!g.get_sidebar_kb_active());
        assert!(handle_key(&Action::Back, &g));
        assert!(!g.get_discover_retry_focused() && g.get_sidebar_kb_active());
        // A retry hides the button: the focus goes with it.
        g.set_discover_retry_focused(true);
        g.set_discover_landing_failed(false);
        handle_key(&Action::Left, &g);
        assert!(!g.get_discover_retry_focused());
        // Another tab with the flag still set: the sidebar keeps its highlight.
        g.set_discover_retry_focused(true);
        g.set_active_nav(1);
        assert!(g.get_sidebar_kb_active());
    }

    /// OK on Discover in the sidebar goes in, like Right and like on the dashboards.
    #[test]
    fn right_and_ok_enter_from_the_sidebar() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        g.set_active_nav(6);
        g.set_discover_trending(ModelRc::new(VecModel::from(vec![CardItem::default()])));
        for key in [Action::Right, Action::Confirm] {
            g.set_focused_section(-1);
            assert!(handle_key(&key, &g));
            assert_eq!(g.get_focused_section(), 0);
        }
    }

    /// The line above Discover's rows with the remote: filters, search field, and back; Clear only
    /// with a filter set; Down goes in only when there's something.
    #[test]
    fn the_line_above_the_rows() {
        use slint::platform::Key::{DownArrow, LeftArrow};
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        g.set_active_nav(6);
        let one = || ModelRc::new(VecModel::from(vec![CardItem::default()]));
        let at = || {
            assert!(!(g.get_discover_filter_bar_active() && g.get_discover_header_focused()));
            if g.get_discover_filter_bar_active() {
                g.get_discover_filter_bar_focused()
            } else if g.get_discover_header_focused() {
                100 // the search field
            } else {
                -10 + g.get_focused_section() // a row; -11 the sidebar
            }
        };
        let press = |action: Action| assert!(handle_key(&action, &g));
        let field = |key: slint::platform::Key| {
            crate::keys::handle_discover_search(&slint::SharedString::from(key), false, &w);
        };
        const SEARCH: i32 = 100;
        const ROW: i32 = -10;
        const SIDEBAR: i32 = -11;

        g.set_discover_filter_bar_active(true);
        g.set_discover_filter_bar_focused(0);
        // No rows yet: Down stays.
        press(Action::Down);
        assert_eq!(at(), 0);
        for _ in 0..6 {
            press(Action::Right);
        }
        assert_eq!(at(), SEARCH, "no Clear without a filter");
        field(DownArrow);
        assert_eq!(at(), SEARCH);
        field(LeftArrow);
        assert_eq!(at(), 5);
        g.set_discover_trending(one());
        press(Action::Down);
        assert_eq!(at(), ROW);
        press(Action::Up);
        assert_eq!(at(), 5);
        // A filter set: Clear is there, and gone once it's pressed.
        g.set_discover_filters_active(true);
        press(Action::Right);
        assert_eq!(at(), 6);
        press(Action::Right);
        assert_eq!(at(), SEARCH);
        field(LeftArrow);
        assert_eq!(at(), 6);
        // Nothing with that filter: Down stays; with results it goes to the first.
        press(Action::Down);
        assert_eq!(at(), 6);
        g.set_discover_results(one());
        press(Action::Down);
        assert_eq!(at(), ROW);
        g.set_discover_filter_bar_active(true);
        press(Action::Confirm);
        assert_eq!(at(), 0);
        // The line's start leads to the sidebar.
        press(Action::Left);
        assert_eq!(at(), SIDEBAR);
    }

    /// The request page's lists follow the conditions request_detail.slint shows things by.
    #[test]
    fn request_lists_follow_the_shown_elements() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        // Nothing requested, no trailer yet: Request + Watchlist; only the button row.
        assert_eq!(existing_detail_btn_slots(&g), vec![0, 3]);
        assert_eq!(existing_zones(&g), vec![0]);
        g.set_request_detail_overview("o".into());
        g.set_request_detail_cast(ModelRc::new(VecModel::from(vec![
            crate::CastMember::default(),
        ])));
        assert_eq!(existing_zones(&g), vec![0, 1, 2]);
        // Both tiers requested: no Request; a request exists: ⋮ More; blocklist needs the
        // permission and an untouched item.
        g.set_request_detail_status("Requested".into());
        g.set_request_detail_status_4k("Requested".into());
        g.set_request_detail_request_id("7".into());
        g.set_seerr_can_manage_blocklist(true);
        g.set_request_detail_availability("".into());
        assert_eq!(existing_detail_btn_slots(&g), vec![2, 3, 4]);
        // A trailer: shown greyed while checking (with yt-dlp), a stop only once "ok".
        g.set_yt_dlp_available(true);
        g.set_request_detail_trailer_state("checking".into());
        assert!(g.get_request_detail_btn_trailer_shown());
        assert_eq!(existing_detail_btn_slots(&g), vec![2, 3, 4]);
        g.set_request_detail_trailer_state("ok".into());
        assert_eq!(existing_detail_btn_slots(&g), vec![1, 2, 3, 4]);
        // Request Options: Quality unless editing; profiles/tags/seasons when there are any.
        assert_eq!(existing_option_zones(&g), vec![0, 4]);
        g.set_request_options_editing(true);
        g.set_request_detail_media_type("tv".into());
        g.set_request_detail_seasons(ModelRc::new(VecModel::from(vec![
            crate::SeasonItem::default(),
        ])));
        g.set_request_detail_tags(ModelRc::new(VecModel::from(
            vec![crate::TagItem::default()],
        )));
        assert_eq!(existing_option_zones(&g), vec![2, 3, 4]);
    }
}
