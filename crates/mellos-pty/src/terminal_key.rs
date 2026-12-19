use thiserror::Error;

/// One key press for a program in a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalKey {
    Enter,
    Escape,
    Tab,
    Space,
    Up,
    Down,
    Left,
    Right,
    /// A letter, digit or punctuation mark.
    Character(char),
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error(
    "'{given}' is not a key: use enter, esc, tab, space, up, down, left, right, or one \
     letter, digit or punctuation mark"
)]
pub struct TerminalKeyError {
    given: String,
}

impl TerminalKey {
    /// Reads a key by its name (`enter`, `esc`, `up`, ...) or as the one character it types.
    pub fn parse(given: &str) -> Result<Self, TerminalKeyError> {
        let named = match given.to_ascii_lowercase().as_str() {
            "enter" | "return" => Some(Self::Enter),
            "esc" | "escape" => Some(Self::Escape),
            "tab" => Some(Self::Tab),
            "space" => Some(Self::Space),
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            _ => None,
        };
        if let Some(key) = named {
            return Ok(key);
        }
        let mut characters = given.chars();
        match (characters.next(), characters.next()) {
            (Some(character), None) if character.is_ascii_graphic() => {
                Ok(Self::Character(character))
            }
            _ => Err(TerminalKeyError {
                given: given.to_owned(),
            }),
        }
    }

    /// The bytes a terminal sends the program for this key.
    #[must_use]
    pub fn input_bytes(self) -> Vec<u8> {
        match self {
            Self::Enter => b"\r".to_vec(),
            Self::Escape => b"\x1b".to_vec(),
            Self::Tab => b"\t".to_vec(),
            Self::Space => b" ".to_vec(),
            Self::Up => b"\x1b[A".to_vec(),
            Self::Down => b"\x1b[B".to_vec(),
            Self::Right => b"\x1b[C".to_vec(),
            Self::Left => b"\x1b[D".to_vec(),
            Self::Character(character) => character.to_string().into_bytes(),
        }
    }
}
