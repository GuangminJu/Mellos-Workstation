use crate::protocol::PtyDimensions;

/// What a person looking at the terminal sees: the text on its screen after the program's
/// output so far, one line per row, without the empty rows below the last text.
///
/// `output` may begin in the middle of the program's output (the replay buffer keeps only the
/// newest part); a program that redraws its screen has by then drawn it again.
#[must_use]
pub fn screen_text(output: &[u8], dimensions: PtyDimensions) -> String {
    let mut parser = vt100::Parser::new(dimensions.rows(), dimensions.cols(), 0);
    parser.process(output);
    parser.screen().contents().trim_end().to_owned()
}
