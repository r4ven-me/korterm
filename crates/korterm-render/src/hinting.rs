//! How glyphs are hinted and antialiased. The settings come from fontconfig for the chosen
//! family, and map to FreeType load flags the way Alacritty's font backend does it: when
//! fontconfig has no answer, full hinting with antialiasing is used.

use std::ffi::CString;

use fontconfig_sys as fc;
use freetype::face::LoadFlag;

/// fontconfig's hintstyle values (`FC_HINT_STYLE`).
const HINT_NONE: i32 = 0;
const HINT_SLIGHT: i32 = 1;
const HINT_MEDIUM: i32 = 2;
const HINT_FULL: i32 = 3;

/// The rendering settings for one font family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rendering {
    pub antialias: bool,
    pub hinting: bool,
    pub hintstyle: i32,
}

impl Default for Rendering {
    fn default() -> Self {
        Self {
            antialias: true,
            hinting: true,
            hintstyle: HINT_FULL,
        }
    }
}

impl Rendering {
    /// FreeType load flags for these settings, without the render flag.
    pub fn load_flags(self) -> LoadFlag {
        if !self.antialias {
            return if self.hinting && self.hintstyle != HINT_NONE {
                LoadFlag::TARGET_MONO | LoadFlag::MONOCHROME
            } else {
                LoadFlag::NO_HINTING | LoadFlag::MONOCHROME
            };
        }
        if !self.hinting || self.hintstyle == HINT_NONE {
            return LoadFlag::NO_HINTING;
        }
        match self.hintstyle {
            HINT_SLIGHT => LoadFlag::TARGET_LIGHT,
            // Medium and full both use FreeType's default algorithm for greyscale output.
            HINT_MEDIUM | HINT_FULL => LoadFlag::TARGET_NORMAL,
            _ => LoadFlag::TARGET_NORMAL,
        }
    }

    /// The settings fontconfig gives `family`, or the defaults if it has none.
    pub fn for_family(family: &str) -> Self {
        let Ok(family) = CString::new(family) else {
            return Self::default();
        };
        // SAFETY: every pattern and configuration pointer is created and destroyed here,
        // null-checked before use, and only read through the getters below.
        unsafe {
            let pattern = fc::FcPatternCreate();
            if pattern.is_null() {
                return Self::default();
            }
            let mut rendering = Self::default();
            let added = fc::FcPatternAddString(
                pattern,
                fc::constants::FC_FAMILY.as_ptr(),
                family.as_ptr().cast(),
            );
            if added != 0 {
                fc::FcDefaultSubstitute(pattern);
                fc::FcConfigSubstitute(std::ptr::null_mut(), pattern, fc::FcMatchPattern);
                let mut result = fc::FcResultMatch;
                let matched = fc::FcFontMatch(std::ptr::null_mut(), pattern, &mut result);
                if !matched.is_null() {
                    rendering = read_rendering(matched, rendering);
                    fc::FcPatternDestroy(matched);
                }
            }
            fc::FcPatternDestroy(pattern);
            rendering
        }
    }
}

/// Reads the rendering properties from a matched pattern, keeping `fallback` for any missing.
///
/// # Safety
/// `pattern` must be a live fontconfig pattern.
unsafe fn read_rendering(pattern: *mut fc::FcPattern, fallback: Rendering) -> Rendering {
    let flag = |object: &std::ffi::CStr| -> Option<bool> {
        let mut value: fc::FcBool = 0;
        (fc::FcPatternGetBool(pattern, object.as_ptr(), 0, &mut value) == fc::FcResultMatch)
            .then_some(value != 0)
    };
    let number = |object: &std::ffi::CStr| -> Option<i32> {
        let mut value: i32 = 0;
        (fc::FcPatternGetInteger(pattern, object.as_ptr(), 0, &mut value) == fc::FcResultMatch)
            .then_some(value)
    };
    Rendering {
        antialias: flag(fc::constants::FC_ANTIALIAS).unwrap_or(fallback.antialias),
        hinting: flag(fc::constants::FC_HINTING).unwrap_or(fallback.hinting),
        hintstyle: number(fc::constants::FC_HINT_STYLE).unwrap_or(fallback.hintstyle),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_hinting_with_antialiasing_is_the_default() {
        assert_eq!(Rendering::default().load_flags(), LoadFlag::TARGET_NORMAL);
    }

    #[test]
    fn slight_hinting_uses_light_flags_and_none_turns_hinting_off() {
        let slight = Rendering {
            hintstyle: HINT_SLIGHT,
            ..Rendering::default()
        };
        assert_eq!(slight.load_flags(), LoadFlag::TARGET_LIGHT);
        let none = Rendering {
            hintstyle: HINT_NONE,
            ..Rendering::default()
        };
        assert_eq!(none.load_flags(), LoadFlag::NO_HINTING);
    }

    #[test]
    fn antialiasing_off_gives_monochrome_flags() {
        let mono = Rendering {
            antialias: false,
            ..Rendering::default()
        };
        assert_eq!(
            mono.load_flags(),
            LoadFlag::TARGET_MONO | LoadFlag::MONOCHROME
        );
    }
}
