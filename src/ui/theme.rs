//! Colors, icons, and how dates are written.

use havasu_ui::{gpui::*, prelude::*};
use matrix_sdk::ruma::MilliSecondsSinceUnixEpoch;
use std::sync::{Arc, LazyLock};

pub const SIDEBAR_WIDTH: Pixels = px(296.);
pub const MARGIN: Pixels = px(8.);
pub const INSPECTOR_WIDTH: Pixels = px(272.);

#[cfg(target_os = "macos")]
pub const MONOSPACE: &str = "Menlo";
#[cfg(target_os = "windows")]
pub const MONOSPACE: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const MONOSPACE: &str = "DejaVu Sans Mono";

/// The accent colors to choose from, like those of macOS.
pub const ACCENTS: [(&str, u32); 7] = [
    ("Blue", 0x0a84ff),
    ("Purple", 0x9b5de5),
    ("Pink", 0xf0487a),
    ("Red", 0xe5484d),
    ("Orange", 0xe8720c),
    ("Green", 0x2a9d4a),
    ("Graphite", 0x6e6e78),
];

macro_rules! symbols {
    ($($name:ident = $system:literal, $drawing:literal;)*) => {
        $(pub const $name: Symbol = Symbol::new($system, $drawing);)*
    };
}

symbols! {
    COMPOSE = "square.and.pencil", "<path d='M12 4.5H6.5a2.5 2.5 0 0 0-2.5 2.5v10.5A2.5 2.5 0 0 0 6.5 20H17a2.5 2.5 0 0 0 2.5-2.5V12'/><path d='M18.6 3.6a1.7 1.7 0 0 1 2.4 2.4l-8.6 8.6-3.2.8.8-3.2z'/>";
    GEAR = "gearshape", "<circle cx='12' cy='12' r='3.2'/><path d='M12 2.8l1.2 2.6 2.4.9 2.7-1 1.6 1.6-1 2.7.9 2.4 2.4 1.2-2.4 1.2-.9 2.4 1 2.7-1.6 1.6-2.7-1-2.4.9L12 21.2l-1.2-2.4-2.4-.9-2.7 1-1.6-1.6 1-2.7-.9-2.4L1.8 12l2.4-1.2.9-2.4-1-2.7 1.6-1.6 2.7 1 2.4-.9z'/>";
    INFO = "info.circle", "<circle cx='12' cy='12' r='9'/><path d='M12 11v5.5'/><path stroke-width='2.4' d='M12 7.6v.01'/>";
    SEND = "arrow.up", "<path stroke-width='2.6' d='M12 19.5v-15M5.5 11L12 4.5l6.5 6.5'/>";
    SMILE = "face.smiling", "<circle cx='12' cy='12' r='9'/><path d='M8 14c1 1.8 2.4 2.6 4 2.6s3-.8 4-2.6'/><path stroke-width='2.4' d='M9 9.6v.01M15 9.6v.01'/>";
    REPLY = "arrowshape.turn.up.left", "<path d='M10 5L3.5 11 10 17v-3.8c5 0 8 1.3 10.5 5C20 12.500 16.500 8.800 10 8.800z'/>";
    DOWN = "chevron.down", "<path d='M5 9.500l7 7 7-7'/>";
    LOCK = "lock.fill", "<rect x='5' y='10.500' width='14' height='10' rx='2.500' fill='#000'/><path d='M8 10.500V7.500a4 4 0 0 1 8 0v3'/>";
    SHIELD = "checkmark.shield", "<path d='M12 3l7.500 2.800v5.700c0 4.500-3 7.700-7.500 9.500-4.500-1.800-7.500-5-7.500-9.500V5.800z'/><path d='M8.700 12l2.400 2.400 4.300-4.800'/>";
    WARNING = "exclamationmark.triangle", "<path d='M12 4L2.800 19.500h18.400z'/><path d='M12 10v4.500'/><path stroke-width='2.400' d='M12 17v.01'/>";
    BELL = "bell", "<path d='M6 16.500V11a6 6 0 0 1 12 0v5.500l1.500 1.500h-15zM10 20.500h4'/>";
    BELL_OFF = "bell.slash.fill", "<path d='M6 16.500V11a6 6 0 0 1 12 0v5.500l1.500 1.500h-15zM10 20.500h4M4 4l16 16'/>";
    STAR = "star", "<path d='M12 3.500l2.600 5.500 6 .8-4.400 4.200 1.100 6-5.300-2.900L6.700 20l1.100-6-4.400-4.200 6-.8z'/>";
    STAR_FILLED = "star.fill", "<path fill='#000' d='M12 3.500l2.600 5.500 6 .8-4.400 4.200 1.100 6-5.300-2.900L6.700 20l1.100-6-4.400-4.200 6-.8z'/>";
    LEAVE = "rectangle.portrait.and.arrow.right", "<path d='M13 4H6.500A2 2 0 0 0 4.500 6v12a2 2 0 0 0 2 2H13M10 12h10.500M16.500 7.500L21 12l-4.500 4.500'/>";
    PERSON_ADD = "person.badge.plus", "<circle cx='10' cy='8' r='4'/><path d='M2.500 20.500c.5-4.500 3.500-6.500 7.500-6.500 1.500 0 2.900.3 4 .9M18.500 14.500v6M15.500 17.500h6'/>";
    PEOPLE = "person.2", "<circle cx='9' cy='8.500' r='3.500'/><path d='M2.500 19.500c.4-4 3-5.800 6.500-5.800s6.100 1.800 6.500 5.800M15.500 5.300a3.500 3.500 0 0 1 0 6.400M17.800 14.200c2.200.7 3.500 2.400 3.700 5.300'/>";
    GLOBE = "globe", "<circle cx='12' cy='12' r='9'/><path d='M3 12h18M12 3c2.700 2.700 3.700 5.700 3.700 9s-1 6.300-3.700 9c-2.700-2.700-3.700-5.700-3.700-9s1-6.300 3.700-9z'/>";
    DOCUMENT = "doc.fill", "<path fill='#000' d='M6.500 3H13l5 5v11.500a1.500 1.500 0 0 1-1.500 1.500h-10A1.500 1.500 0 0 1 5 19.500v-15A1.500 1.500 0 0 1 6.500 3z'/>";
    FILM = "film", "<rect x='3.500' y='5' width='17' height='14' rx='2'/><path d='M8 5v14M16 5v14M3.500 9.700H8M3.500 14.300H8M16 9.700h4.500M16 14.300h4.500'/>";
    MUSIC = "music.note", "<path d='M9 17.500V5.500l10-2v12'/><ellipse cx='6.500' cy='17.500' rx='2.500' ry='2.200' fill='#000'/><ellipse cx='16.500' cy='15.500' rx='2.500' ry='2.200' fill='#000'/>";
    DOWNLOAD = "arrow.down.circle", "<circle cx='12' cy='12' r='9'/><path d='M12 7.500v8.500M8.500 12.800L12 16.300l3.500-3.500'/>";
    BUBBLES = "bubble.left.and.bubble.right.fill", "<path fill='#000' d='M4.500 4h9A2.500 2.500 0 0 1 16 6.500v4a2.500 2.500 0 0 1-2.500 2.500H8l-3.500 3v-3A2.500 2.500 0 0 1 2 10.500v-4A2.500 2.500 0 0 1 4.500 4z'/><path d='M18.500 9.500h.8a2.200 2.200 0 0 1 2.200 2.200v3.600a2.200 2.200 0 0 1-2.200 2.200v2.700l-3.100-2.700H12a2.200 2.200 0 0 1-2-1.300'/>";
}

/// The color behind all messages.
pub fn background(environment: &Environment) -> Hsla {
    if environment.dark {
        rgb(0x15151b).into()
    } else {
        rgb(0xfafafc).into()
    }
}

/// The bubbles of other people.
pub fn bubble(environment: &Environment) -> Hsla {
    if environment.dark {
        rgba(0x34343df2).into()
    } else {
        rgba(0xe9e9eef5).into()
    }
}

/// Barely visible lines.
pub fn hairline(environment: &Environment) -> Hsla {
    environment.label().opacity(0.09)
}

pub fn red(environment: &Environment) -> Hsla {
    rgb(if environment.dark { 0xff6961 } else { 0xd70015 }).into()
}

pub fn green(environment: &Environment) -> Hsla {
    rgb(if environment.dark { 0x32d74b } else { 0x248a3d }).into()
}

/// A color that belongs to a person or a room, and the one it fades into.
pub fn identity_colors(id: &str) -> (Hsla, Hsla) {
    const COLORS: [(u32, u32); 8] = [
        (0xff9f6b, 0xe85d4a),
        (0xffc65c, 0xe98b1f),
        (0x7fd98a, 0x2f9e5b),
        (0x6fd6d1, 0x1f8f9b),
        (0x78b9ff, 0x2f6fe0),
        (0xa99bff, 0x6a4fd8),
        (0xe69af0, 0xa845b8),
        (0xff9cb8, 0xd94a78),
    ];
    let hash = id.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    // The upper bits are the ones that differ between similar names.
    let (light, deep) = COLORS[(hash >> 24) as usize % COLORS.len()];
    (rgb(light).into(), rgb(deep).into())
}

/// The name above a message, in the color of the picture next to it.
pub fn name_color(id: &str, environment: &Environment) -> Hsla {
    let (light, deep) = identity_colors(id);
    if environment.dark {
        light
    } else {
        Hsla {
            l: deep.l.min(0.4),
            ..deep
        }
    }
}

pub const WALLPAPERS: [&str; 4] = ["Plain", "Lagoon", "Dusk", "Dune"];

/// Soft colors for the glass to pick up.
pub fn wallpaper(index: usize, is_dark: bool) -> Option<Arc<Image>> {
    static ALL: LazyLock<Vec<[Arc<Image>; 2]>> = LazyLock::new(|| {
        let palettes: [[[&str; 5]; 2]; 3] = [
            [
                ["#f1f6fb", "#a9d6f5", "#b9efe4", "#d6ccfa", "#cfe6ff"],
                ["#0f1420", "#17406b", "#0f5a5c", "#3b2f78", "#123055"],
            ],
            [
                ["#fbf3f4", "#ffc9b5", "#f3bfe0", "#c9c6fb", "#ffe0c2"],
                ["#17111d", "#7a3340", "#5f2a63", "#2f2f73", "#54302c"],
            ],
            [
                ["#faf6ef", "#f7dcae", "#f5c6a5", "#d9e3bd", "#fbe9cb"],
                ["#16140f", "#5d4620", "#623524", "#3a4527", "#453a24"],
            ],
        ];
        palettes
            .iter()
            .map(|modes| {
                modes.map(|[base, a, b, c, d]| {
                    let glow = |id: &str, color: &str, x: u32, y: u32, radius: u32| {
                        format!(
                            "<radialGradient id='{id}' gradientUnits='userSpaceOnUse' cx='{x}' cy='{y}' r='{radius}'>\
                             <stop offset='0' stop-color='{color}' stop-opacity='.95'/>\
                             <stop offset='.5' stop-color='{color}' stop-opacity='.42'/>\
                             <stop offset='1' stop-color='{color}' stop-opacity='0'/></radialGradient>"
                        )
                    };
                    let gradients = [
                        glow("a", a, 180, 120, 720),
                        glow("b", b, 1450, 260, 680),
                        glow("c", c, 1180, 960, 760),
                        glow("d", d, 330, 900, 640),
                    ]
                    .concat();
                    let layers: String = ["a", "b", "c", "d"]
                        .iter()
                        .map(|id| format!("<rect width='1600' height='1000' fill='url(#{id})'/>"))
                        .collect();
                    let svg = format!(
                        "<svg xmlns='http://www.w3.org/2000/svg' width='1600' height='1000'><defs>{gradients}</defs>\
                         <rect width='1600' height='1000' fill='{base}'/>{layers}</svg>"
                    );
                    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
                })
            })
            .collect()
    });
    ALL.get(index.checked_sub(1)?)
        .map(|modes| modes[usize::from(is_dark)].clone())
}

/// A small, bold line above a section.
pub fn heading(title: impl Into<SharedString>, environment: &Environment) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(environment.secondary_label())
        .child(title.into())
}

fn zoned(time: MilliSecondsSinceUnixEpoch) -> jiff::Zoned {
    let milliseconds = i64::from(time.get());
    jiff::Timestamp::from_millisecond(milliseconds)
        .unwrap_or_default()
        .to_zoned(jiff::tz::TimeZone::system())
}

/// The time of day.
pub fn clock(time: MilliSecondsSinceUnixEpoch) -> String {
    static HAS_24_HOURS: LazyLock<bool> = LazyLock::new(|| {
        ["LC_ALL", "LC_TIME", "LANG"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|locale| !locale.is_empty())
            .is_some_and(|locale| {
                !["C", "POSIX", "en_US", "en_CA", "en_AU", "en_IN", "en_NZ"]
                    .iter()
                    .any(|prefix| locale.split('.').next() == Some(prefix))
            })
    });
    let format = if *HAS_24_HOURS { "%H:%M" } else { "%-I:%M %p" };
    zoned(time).strftime(format).to_string()
}

/// The day, as briefly as possible.
pub fn day(time: MilliSecondsSinceUnixEpoch) -> String {
    describe_day(zoned(time).date(), jiff::Zoned::now().date())
}

fn describe_day(date: jiff::civil::Date, today: jiff::civil::Date) -> String {
    let days = (today - date).get_days();
    if days == 0 {
        "Today".into()
    } else if days == 1 {
        "Yesterday".into()
    } else if (2..7).contains(&days) {
        date.strftime("%A").to_string()
    } else if date.year() == today.year() {
        date.strftime("%B %-d").to_string()
    } else {
        date.strftime("%B %-d, %Y").to_string()
    }
}

/// The time for today, and the day for anything else.
pub fn moment(time: MilliSecondsSinceUnixEpoch) -> String {
    let (date, today) = (zoned(time).date(), jiff::Zoned::now().date());
    let days = (today - date).get_days();
    match days {
        0 => clock(time),
        1 => "Yesterday".into(),
        2..7 => date.strftime("%a").to_string(),
        _ if date.year() == today.year() => date.strftime("%b %-d").to_string(),
        _ => date.strftime("%Y").to_string(),
    }
}

/// The size of a file.
pub fn bytes(length: u64) -> String {
    let length = length as f64;
    if length < 1000. {
        format!("{length} bytes")
    } else if length < 1e6 {
        format!("{:.0} KB", length / 1e3)
    } else if length < 1e9 {
        format!("{:.1} MB", length / 1e6)
    } else {
        format!("{:.1} GB", length / 1e9)
    }
}

#[cfg(test)]
mod tests {
    use super::{bytes, describe_day};
    use jiff::civil::date;

    #[test]
    fn describes_days() {
        let today = date(2026, 3, 3);
        let day = |year, month, day| describe_day(date(year, month, day), today);
        assert_eq!(day(2026, 3, 3), "Today");
        assert_eq!(day(2026, 3, 2), "Yesterday");
        assert_eq!(day(2026, 2, 26), "Thursday");
        assert_eq!(day(2026, 1, 9), "January 9");
        assert_eq!(day(2025, 12, 31), "December 31, 2025");
        // More than a month, which must not count as a few days.
        assert_eq!(day(2026, 1, 31), "January 31");
    }

    #[test]
    fn describes_sizes() {
        assert_eq!(bytes(12), "12 bytes");
        assert_eq!(bytes(45_300), "45 KB");
        assert_eq!(bytes(2_500_000), "2.5 MB");
    }
}
