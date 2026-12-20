//! Tether's icons: simple outline glyphs on a 24-point grid, drawn for this app.
//! They are SVG assets served to GPUI, tinted with the text colour where they are used.

use std::borrow::Cow;

pub struct Assets;

const HEAD: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">"##;

const ICONS: &[(&str, &str)] = &[
    ("folder", r##"<path fill="#000" stroke="none" d="M2.5 6.5A1.5 1.5 0 0 1 4 5h5.2l2 2H20a1.5 1.5 0 0 1 1.5 1.5v9A1.5 1.5 0 0 1 20 19H4a1.5 1.5 0 0 1-1.5-1.5z"/>"##),
    ("folder_outline", r##"<path d="M3 6.5A1.5 1.5 0 0 1 4.5 5H9l2 2h8.5A1.5 1.5 0 0 1 21 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5z"/>"##),
    ("new_folder", r##"<path d="M3 6.5A1.5 1.5 0 0 1 4.5 5H9l2 2h8.5A1.5 1.5 0 0 1 21 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5z"/><path d="M12 10.5v5M9.5 13h5"/>"##),
    ("file", r##"<path d="M6.5 3H14l5 5v12a1 1 0 0 1-1 1H6.5a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z"/><path d="M14 3v5h5"/>"##),
    ("doc", r##"<path d="M6.5 3H14l5 5v12a1 1 0 0 1-1 1H6.5a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z"/><path d="M14 3v5h5M9 13h6M9 17h6"/>"##),
    ("image", r##"<rect x="3" y="4" width="18" height="16" rx="2.5"/><circle cx="9" cy="9.5" r="1.6"/><path d="M21 15.5l-4.5-4.5L7 20"/>"##),
    ("video", r##"<rect x="2.5" y="6" width="13.5" height="12" rx="2.5"/><path d="M16 10.5l5.5-3.5v10L16 13.5z"/>"##),
    ("audio", r##"<path d="M9 18V5.5l11-2V16"/><circle cx="6.5" cy="18" r="2.5"/><circle cx="17.5" cy="16" r="2.5"/>"##),
    ("archive", r##"<rect x="3" y="4" width="18" height="5" rx="1.2"/><path d="M5 9v10a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V9M10 13h4"/>"##),
    ("android", r##"<path d="M4.5 18a7.5 7.5 0 0 1 15 0z"/><path d="M7.5 11 5.5 7.5M16.5 11l2-3.5"/><circle cx="9.3" cy="14.5" r=".9" fill="#000"/><circle cx="14.7" cy="14.5" r=".9" fill="#000"/>"##),
    ("phone", r##"<rect x="6" y="2" width="12" height="20" rx="2.5"/><path d="M10.5 18.5h3"/>"##),
    ("laptop", r##"<rect x="4" y="5" width="16" height="11" rx="1.5"/><path d="M2 19.5h20"/>"##),
    ("apps", r##"<circle cx="5" cy="5" r="1.9" fill="#000" stroke="none"/><circle cx="5" cy="12" r="1.9" fill="#000" stroke="none"/><circle cx="5" cy="19" r="1.9" fill="#000" stroke="none"/><circle cx="12" cy="5" r="1.9" fill="#000" stroke="none"/><circle cx="12" cy="12" r="1.9" fill="#000" stroke="none"/><circle cx="12" cy="19" r="1.9" fill="#000" stroke="none"/><circle cx="19" cy="5" r="1.9" fill="#000" stroke="none"/><circle cx="19" cy="12" r="1.9" fill="#000" stroke="none"/><circle cx="19" cy="19" r="1.9" fill="#000" stroke="none"/>"##),
    ("info", r##"<circle cx="12" cy="12" r="9"/><path d="M12 11v5.5"/><circle cx="12" cy="7.8" r="1.1" fill="#000" stroke="none"/>"##),
    ("settings", r##"<path d="M11.53 2.51 L13.39 2.60 L14.43 5.22 L15.70 5.82 L18.38 4.96 L19.63 6.34 L18.51 8.92 L18.98 10.25 L21.49 11.53 L21.40 13.39 L18.78 14.43 L18.18 15.70 L19.04 18.38 L17.66 19.63 L15.08 18.51 L13.75 18.98 L12.47 21.49 L10.61 21.40 L9.57 18.78 L8.30 18.18 L5.62 19.04 L4.37 17.66 L5.49 15.08 L5.02 13.75 L2.51 12.47 L2.60 10.61 L5.22 9.57 L5.82 8.30 L4.96 5.62 L6.34 4.37 L8.92 5.49 L10.25 5.02z"/><circle cx="12" cy="12" r="3"/>"##),
    ("search", r##"<circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4.3-4.3"/>"##),
    ("bell", r##"<path d="M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15z"/><path d="M10 20.5a2 2 0 0 0 4 0"/>"##),
    ("battery", r##"<rect x="7" y="4.5" width="10" height="17" rx="2"/><path d="M10 2.5h4"/><rect x="9.5" y="9" width="5" height="10" rx=".8" fill="#000" stroke="none"/>"##),
    ("bolt", r##"<path fill="#000" stroke="none" d="M13.5 2 5 13.5h6L10 22l8.5-11.5h-6z"/>"##),
    ("wifi", r##"<path d="M2.5 9a14 14 0 0 1 19 0M5.8 12.5a9.5 9.5 0 0 1 12.4 0M9 16a5 5 0 0 1 6 0"/><circle cx="12" cy="19.3" r="1.2" fill="#000" stroke="none"/>"##),
    ("nav_back", r##"<path d="M17 5v14L6 12z"/>"##),
    ("nav_home", r##"<circle cx="12" cy="12" r="7"/>"##),
    ("nav_recents", r##"<rect x="6" y="6" width="12" height="12" rx="2"/>"##),
    ("arrow_back", r##"<path d="M19 12H5M11 6l-6 6 6 6"/>"##),
    ("arrow_forward", r##"<path d="M5 12h14M13 6l6 6-6 6"/>"##),
    ("arrow_down", r##"<path d="M12 5v14M6 13l6 6 6-6"/>"##),
    ("arrow_up", r##"<path d="M12 19V5M6 11l6-6 6 6"/>"##),
    ("refresh", r##"<path d="M20 12a8 8 0 1 1-2.4-5.7"/><path d="M20 4v5h-5"/>"##),
    ("upload", r##"<path d="M12 15.5V4M7 9l5-5 5 5"/><path d="M4 16.5V19a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-2.5"/>"##),
    ("download", r##"<path d="M12 4v11.5M7 10.5l5 5 5-5"/><path d="M4 16.5V19a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-2.5"/>"##),
    ("edit", r##"<path d="M4 20h4L19 9l-4-4L4 16z"/><path d="M13 7l4 4"/>"##),
    ("delete", r##"<path d="M4 7h16M9.5 7V4.5h5V7M6.5 7l1 13h9l1-13M10 11v5M14 11v5"/>"##),
    ("eye", r##"<path d="M2 12s3.5-6.5 10-6.5S22 12 22 12s-3.5 6.5-10 6.5S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>"##),
    ("eye_off", r##"<path d="M2 12s3.5-6.5 10-6.5S22 12 22 12s-3.5 6.5-10 6.5S2 12 2 12z"/><circle cx="12" cy="12" r="3"/><path d="M4 4l16 16"/>"##),
    ("close", r##"<path d="M6 6l12 12M18 6 6 18"/>"##),
    ("minimize", r##"<path d="M6 17h12"/>"##),
    ("maximize", r##"<rect x="5.5" y="5.5" width="13" height="13" rx="2"/>"##),
    ("restore", r##"<rect x="5" y="8" width="11" height="11" rx="2"/><path d="M8.5 5H17a2 2 0 0 1 2 2v8.5"/>"##),
    ("pin", r##"<path d="M12 16.5V22M8.5 3h7l-1 6.5 3.5 4H6l3.5-4z"/>"##),
    ("plus", r##"<path d="M12 5v14M5 12h14"/>"##),
    ("check", r##"<path d="M5 12.5l4.5 4.5L19 7.5"/>"##),
    ("chevron_right", r##"<path d="M9.5 5.5 16 12l-6.5 6.5"/>"##),
    ("camera", r##"<path d="M3.5 8.5A1.5 1.5 0 0 1 5 7h2.5l2-2.5h5l2 2.5H19a1.5 1.5 0 0 1 1.5 1.5v9.5A1.5 1.5 0 0 1 19 19.5H5A1.5 1.5 0 0 1 3.5 18z"/><circle cx="12" cy="13" r="3.5"/>"##),
    ("power", r##"<path d="M12 3v8.5"/><path d="M6.3 6.8a8 8 0 1 0 11.4 0"/>"##),
    ("moon", r##"<path d="M20 14.5A8.5 8.5 0 1 1 9.5 4a7 7 0 0 0 10.5 10.5z"/>"##),
    ("coffee", r##"<path d="M4 9.5h12v4.5a5 5 0 0 1-5 5H9a5 5 0 0 1-5-5z"/><path d="M16 10.5h1.5a2.5 2.5 0 0 1 0 5H16M8 3.5v3M12 3.5v3"/>"##),
    ("dnd", r##"<circle cx="12" cy="12" r="9"/><path d="M7.5 12h9"/>"##),
    ("clipboard", r##"<rect x="5" y="4" width="14" height="17" rx="2"/><path d="M9 4V2.8h6V4M9 10h6M9 14h6"/>"##),
    ("screenshot", r##"<path d="M4 8.5V5a1 1 0 0 1 1-1h3.5M15.5 4H19a1 1 0 0 1 1 1v3.5M20 15.5V19a1 1 0 0 1-1 1h-3.5M8.5 20H5a1 1 0 0 1-1-1v-3.5"/><circle cx="12" cy="12" r="3"/>"##),
    ("palette", r##"<path d="M12 3a9 9 0 0 0 0 18c1.2 0 1.8-.8 1.8-1.7 0-1.2-1-1.6-1-2.6 0-1 .8-1.7 1.8-1.7H17a4 4 0 0 0 4-4c0-4.4-4-8-9-8z"/><circle cx="7.5" cy="11.5" r="1.1" fill="#000" stroke="none"/><circle cx="10" cy="7.3" r="1.1" fill="#000" stroke="none"/><circle cx="14.8" cy="7.3" r="1.1" fill="#000" stroke="none"/>"##),
    ("monitor", r##"<rect x="3" y="4" width="18" height="12" rx="1.5"/><path d="M8 20h8M12 16v4"/>"##),
    ("home", r##"<path d="M4 11 12 4l8 7v9h-5.5v-6h-5v6H4z"/>"##),
    ("storage", r##"<path d="M7 3h8l4 4v13a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z"/><path d="M10 3v4M13 3v4"/>"##),
    ("memory", r##"<rect x="7" y="7" width="10" height="10" rx="1.2"/><path d="M9.5 3v4M14.5 3v4M9.5 17v4M14.5 17v4M3 9.5h4M3 14.5h4M17 9.5h4M17 14.5h4"/>"##),
    ("thermometer", r##"<path d="M10 14.5V5a2 2 0 0 1 4 0v9.5a4 4 0 1 1-4 0z"/>"##),
    ("timer", r##"<circle cx="12" cy="13" r="8"/><path d="M12 9v4l2.5 2.5M9.5 2.5h5"/>"##),
    ("shield", r##"<path d="M12 3l7.5 3v5.5c0 4.5-3.2 8.3-7.5 9.5-4.3-1.2-7.5-5-7.5-9.5V6z"/>"##),
    ("tune", r##"<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>"##),
    ("cable", r##"<path d="M7 3v5M12 3v5M5 8h9v4a4.5 4.5 0 0 1-9 0zM9.5 16.5V21"/>"##),
    ("open", r##"<path d="M14 4h6v6M20 4l-9 9"/><path d="M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5"/>"##),
    ("bluetooth", r##"<path d="M7 7.5l10 9-5 4.5V3l5 4.5-10 9"/>"##),
    ("signal", r##"<path fill="#000" stroke="none" d="M3 20h3.5v-4H3zM8.5 20H12v-8H8.5zM14 20h3.5V8H14zM19.5 20H23V4h-3.5z" transform="translate(-1 0)"/>"##),
    ("airplane", r##"<path d="M12 2.5c1 0 1.6 1 1.6 2v5l7.4 4.3v2l-7.4-2.3v4.8l2.2 1.7v1.6L12 20.6l-3.8 1v-1.6l2.2-1.7v-4.8L3 15.8v-2l7.4-4.3v-5c0-1 .6-2 1.6-2z"/>"##),
    ("location", r##"<path d="M12 21.5s-6.5-6.2-6.5-11.5a6.5 6.5 0 0 1 13 0c0 5.3-6.5 11.5-6.5 11.5z"/><circle cx="12" cy="10" r="2.3"/>"##),
    ("rotate", r##"<rect x="7.5" y="5" width="9" height="14" rx="1.8"/><path d="M3.5 9.5a8.5 8.5 0 0 1 4-5.5M3 5v4.5h4.5M20.5 14.5a8.5 8.5 0 0 1-4 5.5M21 19v-4.5h-4.5"/>"##),
    ("battery_saver", r##"<rect x="7" y="4.5" width="10" height="17" rx="2"/><path d="M10 2.5h4M12 10v6M9 13h6"/>"##),
    ("sun", r##"<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4"/>"##),
    ("speaker_here", r##"<rect x="3" y="4" width="13" height="9" rx="1.5"/><path d="M1.5 16h16"/><path d="M19.5 8.5a3 3 0 0 1 0 5M21.5 6.5a6 6 0 0 1 0 9"/>"##),
    ("volume", r##"<path d="M4 9.5h3.5L12 5.5v13l-4.5-4H4z"/><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11"/>"##),
    ("volume_off", r##"<path d="M4 9.5h3.5L12 5.5v13l-4.5-4H4z"/><path d="M16 9.5l5 5M21 9.5l-5 5"/>"##),
    ("ring", r##"<path d="M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15z"/><path d="M10 20.5a2 2 0 0 0 4 0M3 7.5a9 9 0 0 1 2.5-4M21 7.5a9 9 0 0 0-2.5-4"/>"##),
    ("alarm", r##"<circle cx="12" cy="13" r="7.5"/><path d="M12 9.5V13l2.5 2M3.5 6 7 3M20.5 6 17 3"/>"##),
    ("play", r##"<path fill="#000" stroke="none" d="M7.5 4.8v14.4a1 1 0 0 0 1.5.9l11.3-7.2a1 1 0 0 0 0-1.8L9 3.9a1 1 0 0 0-1.5.9z"/>"##),
    ("pause", r##"<rect x="6" y="4.5" width="4" height="15" rx="1.2" fill="#000" stroke="none"/><rect x="14" y="4.5" width="4" height="15" rx="1.2" fill="#000" stroke="none"/>"##),
    ("skip_next", r##"<path fill="#000" stroke="none" d="M5 5.6v12.8a1 1 0 0 0 1.5.8l9.3-6.4a1 1 0 0 0 0-1.6L6.5 4.8A1 1 0 0 0 5 5.6z"/><rect x="17" y="4.5" width="2.6" height="15" rx="1" fill="#000" stroke="none"/>"##),
    ("skip_previous", r##"<path fill="#000" stroke="none" d="M19 5.6v12.8a1 1 0 0 1-1.5.8l-9.3-6.4a1 1 0 0 1 0-1.6l9.3-6.4a1 1 0 0 1 1.5.8z"/><rect x="4.4" y="4.5" width="2.6" height="15" rx="1" fill="#000" stroke="none"/>"##),
    ("music", r##"<path d="M9 18V5.5l11-2V16"/><circle cx="6.5" cy="18" r="2.5" fill="#000"/><circle cx="17.5" cy="16" r="2.5" fill="#000"/>"##),
    ("reply", r##"<path d="M10 5 3.5 11l6.5 6M4 11h9.5a7 7 0 0 1 7 7v1"/>"##),
    ("send", r##"<path d="M4 4.5 21 12 4 19.5l2.5-7.5z"/><path d="M6.5 12H13"/>"##),
    ("clear_all", r##"<path d="M5 8h14M7 12h12M9 16h10"/>"##),
    ("text_size", r##"<path d="M4 18 9 6l5 12M5.8 14h6.4M15 18l3-7 3 7M15.9 16h4.2"/>"##),
    ("speed", r##"<path d="M4 17a8 8 0 1 1 16 0"/><path d="M12 17l4-5"/>"##),
    ("touch", r##"<path d="M9.5 11V5.5a1.5 1.5 0 0 1 3 0V11l5 1.2a2 2 0 0 1 1.5 2.3l-.9 5.5H10l-4-4.8a1.5 1.5 0 0 1 2.2-2l1.3 1.3"/>"##),
    ("buddy", r##"<rect x="4" y="6" width="16" height="13" rx="4"/><circle cx="9" cy="12.5" r="1.2" fill="#000" stroke="none"/><circle cx="15" cy="12.5" r="1.2" fill="#000" stroke="none"/><path d="M12 6V3M10 16h4"/>"##),
];

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let Some(name) = path.strip_prefix("icons/").and_then(|p| p.strip_suffix(".svg")) else { return Ok(None) };
        Ok(ICONS.iter().find(|(n, _)| *n == name).map(|(_, body)| Cow::Owned(format!("{HEAD}{body}</svg>").into_bytes())))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<gpui::SharedString>> {
        Ok(if path.starts_with("icons") { ICONS.iter().map(|(n, _)| format!("icons/{n}.svg").into()).collect() } else { Vec::new() })
    }
}

/// The asset path of a named icon.
pub fn path(name: &str) -> String {
    debug_assert!(ICONS.iter().any(|(n, _)| *n == name), "no icon {name}");
    format!("icons/{name}.svg")
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_icon_parses() {
        for (name, body) in super::ICONS {
            let svg = format!("{}{body}</svg>", super::HEAD);
            assert!(usvg::Tree::from_str(&svg, &usvg::Options::default()).is_ok(), "{name}");
        }
    }
}
