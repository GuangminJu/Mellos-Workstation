use std::fmt;

use crate::protocol::PtyDimensions;

/// Point-in-time plain-text view of a terminal screen, decoupled from VT100 parser state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenSnapshot {
    /// Visible rows from top (`0`) to bottom (`rows - 1`), without trailing newlines.
    pub rows: Vec<String>,
    /// Zero-based row index of the cursor.
    pub cursor_row: usize,
    /// Zero-based column index of the cursor.
    pub cursor_col: usize,
}

impl ScreenSnapshot {
    /// Text of the row currently holding the cursor, if within bounds.
    #[must_use]
    pub fn cursor_line(&self) -> Option<&str> {
        self.rows.get(self.cursor_row).map(String::as_str)
    }
}

/// Incremental VT100 terminal screen tracker following a program's output across resizes.
///
/// Unlike replaying a bounded ring buffer, tracking incrementally preserves elements drawn
/// once (such as a standing prompt) even after long output has rotated out of the buffer.
pub struct TerminalScreen {
    parser: vt100::Parser,
    dimensions: PtyDimensions,
}

impl fmt::Debug for TerminalScreen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalScreen")
            .field("dimensions", &self.dimensions)
            .field("cursor", &self.cursor_position())
            .finish_non_exhaustive()
    }
}

impl TerminalScreen {
    #[must_use]
    pub fn new(dimensions: PtyDimensions) -> Self {
        Self {
            parser: vt100::Parser::new(dimensions.rows(), dimensions.cols(), 0),
            dimensions,
        }
    }

    pub fn observe_output(&mut self, output: &[u8], dimensions: PtyDimensions) {
        if self.dimensions != dimensions {
            self.parser
                .screen_mut()
                .set_size(dimensions.rows(), dimensions.cols());
            self.dimensions = dimensions;
        }
        self.parser.process(output);
    }

    #[must_use]
    pub const fn dimensions(&self) -> PtyDimensions {
        self.dimensions
    }

    /// All visible rows from top (`0`) to bottom, without trailing newlines.
    #[must_use]
    pub fn rows(&self) -> Vec<String> {
        let screen = self.parser.screen();
        screen.rows(0, screen.size().1).collect()
    }

    /// Zero-based `(row, col)` cursor position on the current screen.
    #[must_use]
    pub fn cursor_position(&self) -> (usize, usize) {
        let (row, col) = self.parser.screen().cursor_position();
        (usize::from(row), usize::from(col))
    }

    /// Zero-based row index of the cursor.
    #[must_use]
    pub fn cursor_row(&self) -> usize {
        usize::from(self.parser.screen().cursor_position().0)
    }

    /// Captures a plain-text snapshot of all visible rows and cursor coordinates.
    #[must_use]
    pub fn snapshot(&self) -> ScreenSnapshot {
        let (cursor_row, cursor_col) = self.cursor_position();
        ScreenSnapshot {
            rows: self.rows(),
            cursor_row,
            cursor_col,
        }
    }

    /// Full visible screen contents without empty trailing rows.
    #[must_use]
    pub fn text(&self) -> String {
        self.parser.screen().contents().trim_end().to_owned()
    }
}

/// What a person looking at the terminal sees: the text on its screen after the program's
/// output so far, one line per row, without the empty rows below the last text.
///
/// `output` may begin in the middle of the program's output (the replay buffer keeps only the
/// newest part); a program that redraws its screen has by then drawn it again.
#[must_use]
pub fn screen_text(output: &[u8], dimensions: PtyDimensions) -> String {
    let mut screen = TerminalScreen::new(dimensions);
    screen.observe_output(output, dimensions);
    screen.text()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_exposes_rows_cursor_and_tracks_resizes() {
        let initial = PtyDimensions::parse(40, 6).expect("dimensions");
        let mut screen = TerminalScreen::new(initial);
        screen.observe_output(b"\x1b[H\x1b[2Jheader\r\n> prompt\x1b[2;9H", initial);

        let snap = screen.snapshot();
        assert_eq!(snap.cursor_row, 1);
        assert_eq!(snap.cursor_col, 8);
        assert_eq!(snap.cursor_line(), Some("> prompt"));
        assert_eq!(snap.rows[0], "header");
        assert_eq!(screen.cursor_row(), 1);
        assert_eq!(screen.text(), "header\n> prompt");

        let resized = PtyDimensions::parse(60, 10).expect("resized dimensions");
        screen.observe_output(b"!", resized);
        assert_eq!(screen.dimensions(), resized);
        assert_eq!(screen.rows().len(), 10);
        assert_eq!(screen.snapshot().cursor_line(), Some("> prompt!"));
    }
}
