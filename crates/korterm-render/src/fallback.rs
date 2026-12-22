//! Fallback fonts: finds an installed font that has a character the primary font lacks, the way
//! the terminals that do this (Tilix, Pango) ask fontconfig for a font with that character.

use std::ffi::CString;
use std::path::PathBuf;

use fontconfig_sys as fc;

/// Whether `c` is drawn as an emoji by default: those characters use a colour font when one is
/// installed. The ranges are the Unicode `Emoji_Presentation` characters that matter in practice.
pub fn is_emoji_presentation(c: char) -> bool {
    const RANGES: &[(u32, u32)] = &[
        (0x231A, 0x231B),
        (0x23E9, 0x23EC),
        (0x23F0, 0x23F0),
        (0x23F3, 0x23F3),
        (0x25FD, 0x25FE),
        (0x2614, 0x2615),
        (0x2648, 0x2653),
        (0x267F, 0x267F),
        (0x2693, 0x2693),
        (0x26A1, 0x26A1),
        (0x26AA, 0x26AB),
        (0x26BD, 0x26BE),
        (0x26C4, 0x26C5),
        (0x26CE, 0x26CE),
        (0x26D4, 0x26D4),
        (0x26EA, 0x26EA),
        (0x26F2, 0x26F3),
        (0x26F5, 0x26F5),
        (0x26FA, 0x26FA),
        (0x26FD, 0x26FD),
        (0x2705, 0x2705),
        (0x270A, 0x270B),
        (0x2728, 0x2728),
        (0x274C, 0x274C),
        (0x274E, 0x274E),
        (0x2753, 0x2755),
        (0x2757, 0x2757),
        (0x2795, 0x2797),
        (0x27B0, 0x27B0),
        (0x27BF, 0x27BF),
        (0x2B1B, 0x2B1C),
        (0x2B50, 0x2B50),
        (0x2B55, 0x2B55),
        (0x1F004, 0x1F004),
        (0x1F0CF, 0x1F0CF),
        (0x1F18E, 0x1F18E),
        (0x1F191, 0x1F19A),
        (0x1F300, 0x1F64F),
        (0x1F680, 0x1F6FF),
        (0x1F7E0, 0x1F7EB),
        (0x1F90C, 0x1F9FF),
        (0x1FA70, 0x1FAFF),
    ];
    let code = c as u32;
    RANGES.iter().any(|&(lo, hi)| (lo..=hi).contains(&code))
}

/// The file and face index of an installed font that contains `c`. With `colour` only fonts with
/// colour bitmaps are accepted, and the primary family is not consulted: its own fallback chain
/// would otherwise win with a single-colour font. Without `colour`, `family` comes first so that
/// its own fallback chain is used.
pub fn find(family: &str, c: char, colour: bool) -> Option<(PathBuf, i32)> {
    let family = CString::new(family).ok()?;
    // SAFETY: each pattern and charset is created here, null-checked, released before returning,
    // and the strings handed to fontconfig outlive the calls that read them.
    unsafe {
        let pattern = fc::FcPatternCreate();
        if pattern.is_null() {
            return None;
        }
        let charset = fc::FcCharSetCreate();
        if charset.is_null() {
            fc::FcPatternDestroy(pattern);
            return None;
        }
        fc::FcCharSetAddChar(charset, c as u32);
        // The pattern takes its own reference to the charset, so ours can go now.
        fc::FcPatternAddCharSet(pattern, fc::constants::FC_CHARSET.as_ptr(), charset);
        fc::FcCharSetDestroy(charset);
        if !colour {
            fc::FcPatternAddString(
                pattern,
                fc::constants::FC_FAMILY.as_ptr(),
                family.as_ptr().cast(),
            );
        }
        fc::FcPatternAddBool(
            pattern,
            fc::constants::FC_COLOR.as_ptr(),
            colour as fc::FcBool,
        );
        fc::FcDefaultSubstitute(pattern);
        fc::FcConfigSubstitute(std::ptr::null_mut(), pattern, fc::FcMatchPattern);
        let mut result = fc::FcResultMatch;
        let matched = fc::FcFontMatch(std::ptr::null_mut(), pattern, &mut result);
        let found = if matched.is_null() {
            None
        } else {
            let mut file: *mut fc::FcChar8 = std::ptr::null_mut();
            let mut index: i32 = 0;
            let has_file =
                fc::FcPatternGetString(matched, fc::constants::FC_FILE.as_ptr(), 0, &mut file)
                    == fc::FcResultMatch;
            fc::FcPatternGetInteger(matched, fc::constants::FC_INDEX.as_ptr(), 0, &mut index);
            let mut is_colour: fc::FcBool = 0;
            let has_colour =
                fc::FcPatternGetBool(matched, fc::constants::FC_COLOR.as_ptr(), 0, &mut is_colour)
                    == fc::FcResultMatch;
            // A colour request is honoured only by a font that really has colour bitmaps.
            let accepted = !colour || (has_colour && is_colour != 0);
            let path = (accepted && has_file && !file.is_null())
                .then(|| {
                    std::ffi::CStr::from_ptr(file.cast())
                        .to_string_lossy()
                        .into_owned()
                })
                .map(PathBuf::from);
            fc::FcPatternDestroy(matched);
            path.map(|path| (path, index))
        };
        fc::FcPatternDestroy(pattern);
        found
    }
}

/// The first installed colour-bitmap font that contains `c`, in fontconfig's order of preference.
/// `FcFontMatch` returns only the single best font, which for emoji is often a single-colour one
/// that also has the character, so the whole sorted list is searched instead.
pub fn find_colour(c: char) -> Option<(PathBuf, i32)> {
    // SAFETY: the pattern, charset and font set are created here, null-checked, only read through
    // the getters, and released before returning; the font patterns belong to the set.
    unsafe {
        let pattern = fc::FcPatternCreate();
        if pattern.is_null() {
            return None;
        }
        let charset = fc::FcCharSetCreate();
        if charset.is_null() {
            fc::FcPatternDestroy(pattern);
            return None;
        }
        fc::FcCharSetAddChar(charset, c as u32);
        fc::FcPatternAddCharSet(pattern, fc::constants::FC_CHARSET.as_ptr(), charset);
        fc::FcCharSetDestroy(charset);
        fc::FcPatternAddBool(pattern, fc::constants::FC_COLOR.as_ptr(), 1);
        fc::FcDefaultSubstitute(pattern);
        fc::FcConfigSubstitute(std::ptr::null_mut(), pattern, fc::FcMatchPattern);
        let mut result = fc::FcResultMatch;
        let set = fc::FcFontSort(
            std::ptr::null_mut(),
            pattern,
            0,
            std::ptr::null_mut(),
            &mut result,
        );
        let mut found = None;
        if !set.is_null() {
            let count = usize::try_from((*set).nfont).unwrap_or(0);
            if !(*set).fonts.is_null() {
                let fonts = std::slice::from_raw_parts((*set).fonts, count);
                for &font in fonts {
                    let mut is_colour: fc::FcBool = 0;
                    let colour = fc::FcPatternGetBool(
                        font,
                        fc::constants::FC_COLOR.as_ptr(),
                        0,
                        &mut is_colour,
                    ) == fc::FcResultMatch
                        && is_colour != 0;
                    let mut cs: *mut fc::FcCharSet = std::ptr::null_mut();
                    let has_char = fc::FcPatternGetCharSet(
                        font,
                        fc::constants::FC_CHARSET.as_ptr(),
                        0,
                        &mut cs,
                    ) == fc::FcResultMatch
                        && !cs.is_null()
                        && fc::FcCharSetHasChar(cs, c as u32) != 0;
                    if colour && has_char {
                        found = file_of(font);
                        if found.is_some() {
                            break;
                        }
                    }
                }
            }
            fc::FcFontSetDestroy(set);
        }
        fc::FcPatternDestroy(pattern);
        found
    }
}

/// The file and face index recorded in a font pattern.
///
/// # Safety
/// `font` must be a live fontconfig pattern.
unsafe fn file_of(font: *mut fc::FcPattern) -> Option<(PathBuf, i32)> {
    let mut file: *mut fc::FcChar8 = std::ptr::null_mut();
    let has_file = fc::FcPatternGetString(font, fc::constants::FC_FILE.as_ptr(), 0, &mut file)
        == fc::FcResultMatch;
    let mut index: i32 = 0;
    fc::FcPatternGetInteger(font, fc::constants::FC_INDEX.as_ptr(), 0, &mut index);
    (has_file && !file.is_null()).then(|| {
        let path = std::ffi::CStr::from_ptr(file.cast())
            .to_string_lossy()
            .into_owned();
        (PathBuf::from(path), index)
    })
}
