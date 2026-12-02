use super::*;
use base64::Engine;

const LINK: &str = "telchar://pair?v=1&n=aa980150be84faa3788d7d170f02984f084bcaeb6871fe1fe7805ff2505a375c&r=https%3A%2F%2Frelay.example.org&a=192.0.2.10%3A4433&m=mini&s=ses_0123456789abcdef&c=pn00cOpwBxfLmPR62H1EaQ";

fn env(pairs: &[(&str, &str)]) -> Graphics {
    Graphics::from_env(|k| {
        pairs
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.to_string())
    })
}

fn b64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .expect("valid base64")
}

#[test]
fn each_terminal_gets_its_protocol() {
    use Graphics::*;
    let cases: &[(&[(&str, &str)], Graphics)] = &[
        // iTerm2 and WezTerm: iTerm2's inline images.
        (
            &[("TERM_PROGRAM", "iTerm.app"), ("TERM", "xterm-256color")],
            Iterm,
        ),
        (
            &[("TERM_PROGRAM", "WezTerm"), ("TERM", "xterm-256color")],
            Iterm,
        ),
        (&[("TERM_PROGRAM", "WezTerm"), ("TERM", "wezterm")], Iterm),
        (&[("WEZTERM_PANE", "0"), ("TERM", "xterm-256color")], Iterm),
        (
            &[
                ("WEZTERM_EXECUTABLE", "/usr/bin/wezterm-gui"),
                ("TERM", "xterm-256color"),
            ],
            Iterm,
        ),
        // kitty and Ghostty: kitty's protocol.
        (&[("TERM", "xterm-kitty")], Kitty),
        (&[("TERM", "xterm-kitty"), ("KITTY_WINDOW_ID", "1")], Kitty),
        (
            &[("KITTY_WINDOW_ID", "3"), ("TERM", "xterm-256color")],
            Kitty,
        ),
        (&[("TERM", "xterm-ghostty")], Kitty),
        (
            &[("TERM_PROGRAM", "ghostty"), ("TERM", "xterm-ghostty")],
            Kitty,
        ),
        (
            &[("TERM_PROGRAM", "ghostty"), ("TERM", "xterm-256color")],
            Kitty,
        ),
        (
            &[
                ("GHOSTTY_RESOURCES_DIR", "/Applications/Ghostty.app/x"),
                ("TERM", "xterm-256color"),
            ],
            Kitty,
        ),
        // kitty started from iTerm2 inherits TERM_PROGRAM, but sets TERM.
        (
            &[("TERM_PROGRAM", "iTerm.app"), ("TERM", "xterm-kitty")],
            Kitty,
        ),
    ];
    for (vars, want) in cases {
        assert_eq!(env(vars), *want, "{vars:?}");
    }
}

#[test]
fn unknown_or_unsure_terminals_get_text() {
    let cases: &[&[(&str, &str)]] = &[
        &[],
        &[("TERM", "xterm-256color")],
        &[("TERM", "dumb")],
        &[("TERM", "dumb"), ("TERM_PROGRAM", "iTerm.app")],
        &[("TERM", "dumb"), ("KITTY_WINDOW_ID", "1")],
        &[("TERM", "")],
        &[("TERM_PROGRAM", "iTerm.app")],
        &[("TERM", "vt100")],
        &[("TERM", "linux")],
        // Apple's Terminal shows no images.
        &[
            ("TERM_PROGRAM", "Apple_Terminal"),
            ("TERM", "xterm-256color"),
        ],
        // An editor's terminal started from kitty inherits its variables.
        &[
            ("TERM_PROGRAM", "vscode"),
            ("TERM", "xterm-256color"),
            ("KITTY_WINDOW_ID", "1"),
        ],
        &[
            ("TERM_PROGRAM", "Apple_Terminal"),
            ("TERM", "xterm-256color"),
            ("GHOSTTY_RESOURCES_DIR", "/x"),
        ],
        // Another kind of terminal started from iTerm2 or kitty.
        &[("TERM_PROGRAM", "iTerm.app"), ("TERM", "alacritty")],
        &[("KITTY_WINDOW_ID", "1"), ("TERM", "alacritty")],
        &[("WEZTERM_PANE", "1"), ("TERM", "foot")],
        // More than one terminal's variables: not sure.
        &[
            ("KITTY_WINDOW_ID", "1"),
            ("WEZTERM_PANE", "1"),
            ("TERM", "xterm-256color"),
        ],
        &[
            ("KITTY_WINDOW_ID", "1"),
            ("GHOSTTY_RESOURCES_DIR", "/x"),
            ("TERM", "xterm-256color"),
        ],
        // Empty variables count as unset.
        &[
            ("TERM_PROGRAM", ""),
            ("KITTY_WINDOW_ID", ""),
            ("TERM", "xterm-256color"),
        ],
    ];
    for vars in cases {
        assert_eq!(env(vars), Graphics::Text, "{vars:?}");
    }
}

#[test]
fn a_multiplexer_always_gets_text() {
    let terminals: &[&[(&str, &str)]] = &[
        &[("TERM_PROGRAM", "iTerm.app"), ("TERM", "xterm-256color")],
        &[("TERM_PROGRAM", "WezTerm"), ("TERM", "xterm-256color")],
        &[("TERM", "xterm-kitty"), ("KITTY_WINDOW_ID", "1")],
        &[("TERM", "xterm-ghostty"), ("TERM_PROGRAM", "ghostty")],
    ];
    for t in terminals {
        assert_ne!(env(t), Graphics::Text, "{t:?}");
        // tmux or screen set on top.
        for extra in [("TMUX", "/tmp/tmux-501/default,1,0"), ("STY", "1.pts-0")] {
            let mut v = t.to_vec();
            v.push(extra);
            assert_eq!(env(&v), Graphics::Text, "{v:?}");
        }
        // Their TERM inside, with the outer terminal's variables leaking in.
        for term in ["screen", "screen-256color", "tmux", "tmux-256color"] {
            let mut v: Vec<_> = t.iter().copied().filter(|(k, _)| *k != "TERM").collect();
            v.push(("TERM", term));
            assert_eq!(env(&v), Graphics::Text, "{v:?}");
        }
    }
}

#[test]
fn the_image_needs_its_box_of_columns() {
    for g in [Graphics::Iterm, Graphics::Kitty] {
        assert!(g.image_fits(BOX_COLS));
        assert!(g.image_fits(200));
        assert!(!g.image_fits(BOX_COLS - 1));
        assert!(!g.image_fits(0));
    }
    assert!(!Graphics::Text.image_fits(500));
}

#[test]
fn only_kitty_deletes_and_text_shows_nothing() {
    assert_eq!(Graphics::Kitty.delete(), "\x1b_Ga=d,d=I,i=7247,q=2\x1b\\");
    assert_eq!(Graphics::Iterm.delete(), "");
    assert_eq!(Graphics::Text.delete(), "");
    assert_eq!(Graphics::Text.show(b"anything"), "");
}

#[test]
fn the_iterm_sequence() {
    let png = qr_png(LINK).unwrap();
    let s = Graphics::Iterm.show(&png);
    let prefix = format!(
        "\x1b]1337;File=inline=1;size={};width=24;height=12;preserveAspectRatio=1:",
        png.len()
    );
    assert!(s.starts_with(&prefix), "{:?}", &s[..80]);
    assert!(s.ends_with('\x07'));
    let body = &s[prefix.len()..s.len() - 1];
    assert_eq!(b64(body), png);
    // One sequence: no other escape or BEL inside it.
    assert!(!body.contains(['\x1b', '\x07']));
}

/// The kitty chunks of `s`: each one's keys and payload.
fn kitty_chunks(s: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut rest = s;
    while !rest.is_empty() {
        assert!(
            rest.starts_with("\x1b_G"),
            "{:?}",
            &rest[..rest.len().min(40)]
        );
        let end = rest.find("\x1b\\").expect("terminated");
        let inner = &rest[3..end];
        let (keys, payload) = inner.split_once(';').expect("keys;payload");
        out.push((keys.to_string(), payload.to_string()));
        rest = &rest[end + 2..];
    }
    out
}

#[test]
fn the_kitty_sequence_for_a_small_image_is_one_chunk() {
    let s = Graphics::Kitty.show(b"\x89PNG small");
    let chunks = kitty_chunks(&s);
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].0, "a=T,f=100,t=d,i=7247,c=24,C=1,q=2,m=0");
    assert_eq!(b64(&chunks[0].1), b"\x89PNG small");
}

#[test]
fn the_kitty_sequence_is_chunked_at_4096() {
    // 3 full chunks and a part: 12288 + some base64 bytes.
    let data: Vec<u8> = (0..10_000u32).map(|i| (i * 31 % 251) as u8).collect();
    let s = Graphics::Kitty.show(&data);
    let chunks = kitty_chunks(&s);
    let b64_len = data.len().div_ceil(3) * 4;
    assert_eq!(chunks.len(), b64_len.div_ceil(KITTY_CHUNK));
    assert_eq!(chunks[0].0, "a=T,f=100,t=d,i=7247,c=24,C=1,q=2,m=1");
    for (i, (keys, payload)) in chunks.iter().enumerate() {
        let last = i == chunks.len() - 1;
        if i > 0 {
            assert_eq!(keys, if last { "m=0,q=2" } else { "m=1,q=2" });
        }
        if !last {
            assert_eq!(payload.len(), KITTY_CHUNK);
        } else {
            assert!(payload.len() <= KITTY_CHUNK && !payload.is_empty());
        }
    }
    let joined: String = chunks.iter().map(|c| c.1.as_str()).collect();
    assert_eq!(b64(&joined), data);
}

#[test]
fn the_kitty_sequence_at_exactly_one_chunk() {
    // 3072 bytes are exactly 4096 base64 bytes: one chunk, m=0.
    let data = vec![7u8; 3072];
    let chunks = kitty_chunks(&Graphics::Kitty.show(&data));
    assert_eq!(chunks.len(), 1);
    assert!(chunks[0].0.ends_with("m=0"));
    // One byte more starts a second.
    let data = vec![7u8; 3073];
    let chunks = kitty_chunks(&Graphics::Kitty.show(&data));
    assert_eq!(chunks.len(), 2);
    assert!(chunks[0].0.ends_with("m=1"));
    assert_eq!(chunks[1].0, "m=0,q=2");
}

#[test]
fn the_kitty_sequence_carries_the_qr_png() {
    let png = qr_png(LINK).unwrap();
    let chunks = kitty_chunks(&Graphics::Kitty.show(&png));
    let joined: String = chunks.iter().map(|c| c.1.as_str()).collect();
    assert_eq!(b64(&joined), png);
}

/// Check that `png` is `text`'s code: square, each module a block of
/// whole pixels, black where it's dark and white elsewhere, quiet zone
/// included.
fn assert_matches_code(png: &[u8], text: &str) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .expect("a valid PNG")
        .to_luma8();
    let (dark, modules) = modules(text).unwrap();
    let scale = scale_for(modules);
    assert!(scale >= 1);
    assert_eq!(img.width(), img.height(), "square");
    assert_eq!(img.width() as usize, modules * scale);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let (mx, my) = (x as usize / scale, y as usize / scale);
            let want = if dark[my * modules + mx] { 0 } else { 255 };
            assert_eq!(img.get_pixel(x, y).0[0], want, "pixel {x},{y}");
        }
    }
}

#[test]
fn the_png_is_the_code_at_a_whole_scale_with_a_quiet_zone() {
    let png = qr_png(LINK).unwrap();
    assert_matches_code(&png, LINK);
    let (dark, modules) = modules(LINK).unwrap();
    // The quiet zone is light all round.
    for i in 0..modules {
        for q in 0..QUIET {
            assert!(!dark[q * modules + i]);
            assert!(!dark[(modules - 1 - q) * modules + i]);
            assert!(!dark[i * modules + q]);
            assert!(!dark[i * modules + modules - 1 - q]);
        }
    }
    // The code itself: the finder pattern's corner is dark.
    assert!(dark[QUIET * modules + QUIET]);
    // Same code as the half blocks draw: error correction L.
    let code = qrcode::QrCode::with_error_correction_level(LINK, qrcode::EcLevel::L).unwrap();
    assert_eq!(modules, code.width() + 2 * QUIET);
    // A modest image: about TARGET_PX, never smoothed down past a pixel.
    let side = modules * scale_for(modules);
    assert!(side <= TARGET_PX && side > TARGET_PX / 2, "{side}");
}

#[test]
fn a_link_too_long_for_a_qr_code_has_no_image() {
    // Byte mode at L holds at most 2953 bytes.
    let long = format!("telchar://pair?c={}", "x".repeat(3000));
    assert!(qr_png(&long).is_none());
    assert!(modules(&long).is_none());
    // The largest that fits still makes a valid image, at a scale of 2.
    let most = "x".repeat(2953);
    let png = qr_png(&most).unwrap();
    assert_matches_code(&png, &most);
    let (_, m) = modules(&most).unwrap();
    assert_eq!(m, 177 + 2 * QUIET);
    assert_eq!(scale_for(m), 2);
}

#[test]
fn an_empty_text_still_makes_a_code() {
    let png = qr_png("").unwrap();
    assert_matches_code(&png, "");
}

#[test]
fn the_scale_is_whole_and_at_least_one() {
    assert_eq!(scale_for(29), 16);
    assert_eq!(scale_for(TARGET_PX), 1);
    assert_eq!(scale_for(TARGET_PX * 3), 1);
    for m in 21..=185 {
        let s = scale_for(m);
        assert!(s >= 1 && m * s <= TARGET_PX.max(m));
    }
}

/// Bounded property: for links of random length and content, the PNG
/// decodes, is square and is exactly the code. A fixed seed keeps it
/// repeatable.
#[test]
fn any_link_that_fits_makes_a_square_png_of_its_code() {
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = move || {
        // xorshift64*
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        seed.wrapping_mul(0x2545_f491_4f6c_dd1d)
    };
    const ALPHABET: &[u8] =
        b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~%&=?:/";
    for _ in 0..48 {
        let len = (next() % 1200) as usize;
        let text: String = (0..len)
            .map(|_| ALPHABET[(next() % ALPHABET.len() as u64) as usize] as char)
            .collect();
        let link = format!("telchar://pair?v=1&c={text}");
        let png = qr_png(&link).expect("fits");
        assert_matches_code(&png, &link);
        // Both protocols carry it whole.
        let joined: String = kitty_chunks(&Graphics::Kitty.show(&png))
            .into_iter()
            .map(|c| c.1)
            .collect();
        assert_eq!(b64(&joined), png);
    }
}

/// Stress: the biggest code, sent through kitty's chunks, many times.
#[test]
fn the_biggest_code_goes_through_whole() {
    let most = "Z".repeat(2953);
    let png = qr_png(&most).unwrap();
    for _ in 0..20 {
        let s = Graphics::Kitty.show(&png);
        let chunks = kitty_chunks(&s);
        assert!(chunks.len() >= 2);
        let joined: String = chunks.into_iter().map(|c| c.1).collect();
        assert_eq!(b64(&joined), png);
    }
}

/// Every chunk asks for no reply: a reply to any of them would arrive in
/// the dialog as typed keys.
#[test]
fn every_kitty_chunk_carries_q2() {
    for len in [0usize, 10, 3072, 3073, 10_000, 40_000] {
        let data = vec![0xa5u8; len];
        let chunks = kitty_chunks(&Graphics::Kitty.show(&data));
        for (keys, _) in &chunks {
            assert!(keys.split(',').any(|k| k == "q=2"), "{len}: {keys}");
            // Width only: never a row count, which would stretch it.
            assert!(!keys.split(',').any(|k| k.starts_with("r=")), "{keys}");
        }
    }
    let png = qr_png(LINK).unwrap();
    for (keys, _) in kitty_chunks(&Graphics::Kitty.show(&png)) {
        assert!(keys.split(',').any(|k| k == "q=2"), "{keys}");
    }
}

/// A terminal running inside another (zellij, or Neovim's, Vim's or
/// Emacs's terminal) passes images badly or not at all: text, whatever
/// the outer terminal is and whatever the variable's value.
#[test]
fn a_terminal_inside_another_gets_text() {
    let nested = [
        "ZELLIJ",
        "NVIM",
        "INSIDE_EMACS",
        "VIM_TERMINAL",
        "TMUX",
        "STY",
    ];
    let terminals: &[&[(&str, &str)]] = &[
        &[("TERM_PROGRAM", "iTerm.app"), ("TERM", "xterm-256color")],
        &[("TERM_PROGRAM", "WezTerm"), ("TERM", "xterm-256color")],
        &[("WEZTERM_PANE", "0"), ("TERM", "xterm-256color")],
        &[("TERM", "xterm-kitty"), ("KITTY_WINDOW_ID", "1")],
        &[("KITTY_WINDOW_ID", "1"), ("TERM", "xterm-256color")],
        &[("TERM", "xterm-ghostty"), ("TERM_PROGRAM", "ghostty")],
        &[("GHOSTTY_RESOURCES_DIR", "/x"), ("TERM", "xterm-256color")],
    ];
    for var in nested {
        assert_eq!(
            env(&[(var, "1"), ("TERM", "xterm-256color")]),
            Graphics::Text
        );
        for value in ["0", "", "/tmp/nvim.sock", "29.1,comint"] {
            for t in terminals {
                assert_ne!(env(t), Graphics::Text, "{t:?}");
                let mut v = t.to_vec();
                v.push((var, value));
                assert_eq!(env(&v), Graphics::Text, "{v:?}");
            }
        }
    }
}

fn sized(cols: usize, rows: usize, xpixel: usize, ypixel: usize) -> Size {
    Size {
        cols,
        rows,
        xpixel,
        ypixel,
    }
}

#[test]
fn kittys_rows_follow_the_cell_shape() {
    // Cells twice as tall as wide (10x20): 24 columns are 12 rows.
    assert_eq!(kitty_rows(sized(100, 40, 1000, 800)), 12);
    assert_eq!(Graphics::Kitty.rows(sized(100, 40, 1000, 800)), 12);
    // Narrower cells (8x20): 24*8/20 = 9.6, rounded up.
    assert_eq!(kitty_rows(sized(100, 40, 800, 800)), 10);
    // Retina: twice the pixels, same shape.
    assert_eq!(kitty_rows(sized(100, 40, 2000, 1600)), 12);
    // An odd shape (7x17): 24*7/17 = 9.88, rounded up.
    assert_eq!(kitty_rows(sized(80, 24, 560, 408)), 10);
    // Exactly 12 needs no extra row (9x18).
    assert_eq!(kitty_rows(sized(80, 24, 720, 432)), 12);
    // iTerm2 fits its box, so always BOX_ROWS.
    assert_eq!(Graphics::Iterm.rows(sized(100, 40, 800, 800)), BOX_ROWS);
    assert_eq!(Graphics::Text.rows(sized(100, 40, 800, 800)), BOX_ROWS);
}

#[test]
fn kittys_rows_default_when_the_terminal_reports_no_pixels() {
    assert_eq!(kitty_rows(Size::cols(100)), BOX_ROWS);
    assert_eq!(kitty_rows(sized(100, 40, 0, 800)), BOX_ROWS);
    assert_eq!(kitty_rows(sized(100, 40, 1000, 0)), BOX_ROWS);
    assert_eq!(kitty_rows(sized(100, 0, 1000, 800)), BOX_ROWS);
    assert_eq!(kitty_rows(sized(0, 40, 1000, 800)), BOX_ROWS);
    assert_eq!(kitty_rows(sized(0, 0, 0, 0)), BOX_ROWS);
}

#[test]
fn kittys_rows_are_clamped() {
    // Square cells would make 24 rows; wider-than-tall even more.
    assert_eq!(kitty_rows(sized(100, 100, 1000, 1000)), MAX_ROWS);
    assert_eq!(kitty_rows(sized(10, 100, 10_000, 100)), MAX_ROWS);
    // Very tall cells: never fewer than MIN_ROWS.
    assert_eq!(kitty_rows(sized(100, 10, 100, 10_000)), MIN_ROWS);
    // Absurd sizes don't overflow.
    let m = u16::MAX as usize;
    assert!((MIN_ROWS..=MAX_ROWS).contains(&kitty_rows(sized(m, m, m, m))));
    assert_eq!(kitty_rows(sized(1, m, m, 1)), MAX_ROWS);
    // Bounded sweep: always within the clamp.
    for cols in [1, 23, 24, 80, 200, 500] {
        for rows in [1, 10, 24, 60, 200] {
            for xp in [1, 7, 640, 2560, 65535] {
                for yp in [1, 9, 480, 1600, 65535] {
                    let r = kitty_rows(sized(cols, rows, xp, yp));
                    assert!(
                        (MIN_ROWS..=MAX_ROWS).contains(&r),
                        "{cols} {rows} {xp} {yp}: {r}"
                    );
                }
            }
        }
    }
}
