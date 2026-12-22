use crate::protocol::PtyDimensions;

/// Follows the screen of a program that shows its input line before it takes what is typed
/// there. It follows all output: what is drawn once and stays, as the prompt does, leaves the
/// terminal's replay buffer during a long turn.
pub struct InputLine {
    parser: vt100::Parser,
    loading: &'static str,
}

impl std::fmt::Debug for InputLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InputLine")
            .field("size", &self.parser.screen().size())
            .field("loading", &self.loading)
            .finish_non_exhaustive()
    }
}

impl InputLine {
    /// `loading` stands in the row right above the input box while typed text is dropped.
    #[must_use]
    pub fn new(dimensions: PtyDimensions, loading: &'static str) -> Self {
        Self {
            parser: vt100::Parser::new(dimensions.rows(), dimensions.cols(), 0),
            loading,
        }
    }

    pub fn observe_output(&mut self, output: &[u8], dimensions: PtyDimensions) {
        let size = (dimensions.rows(), dimensions.cols());
        if self.parser.screen().size() != size {
            self.parser.screen_mut().set_size(size.0, size.1);
        }
        self.parser.process(output);
    }

    /// Whether what is typed now stays: the row with the cursor has text on it (the prompt), and
    /// the row right above the input box does not say that the program loads. The box's upper
    /// edge is a row of `─`. Only that one row counts, because the conversation above it may
    /// hold any text.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        let screen = self.parser.screen();
        let rows: Vec<String> = screen.rows(0, screen.size().1).collect();
        let input_row = usize::from(screen.cursor_position().0);
        if rows.get(input_row).is_none_or(|row| row.trim().is_empty()) {
            return false;
        }
        let above_box = rows[..input_row]
            .iter()
            .rposition(|row| is_edge(row))
            .and_then(|edge| rows[..edge].last());
        !above_box.is_some_and(|row| row.contains(self.loading))
    }
}

fn is_edge(row: &str) -> bool {
    let row = row.trim();
    !row.is_empty() && row.chars().all(|ch| ch == '─')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows `agy` 1.6.2 draws, with the cursor put behind the prompt.
    fn drawn(above_box: &str) -> String {
        format!("\x1b[H\x1b[2J{above_box}\r\n──────\r\n> \r\n──────\r\n? for shortcuts\x1b[3;3H")
    }

    fn ready(output: &str) -> bool {
        let dimensions = PtyDimensions::parse(40, 10).expect("dimensions");
        let mut line = InputLine::new(dimensions, "Loading conv");
        line.observe_output(output.as_bytes(), dimensions);
        line.is_ready()
    }

    #[test]
    fn the_input_line_is_ready_once_it_is_drawn_and_nothing_loads() {
        assert!(!ready("\x1b[2J"), "nothing is drawn yet");
        assert!(!ready(&drawn("⣷ Loading conversation...")));
        assert!(ready(&drawn("  OK")));
    }

    #[test]
    fn the_same_words_in_the_conversation_do_not_count() {
        assert!(ready(
            &drawn("⣷ Loading conversation...\r\n  OK").replace("[3;3H", "[4;3H")
        ));
    }
}
