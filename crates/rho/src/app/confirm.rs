//! The yes-or-no question a command asks before it changes something.

use std::io::{self, BufRead, Write};

/// Asks `question` on `output`, the stream the command talks to the person
/// on, and reads the answer from standard input. Whether someone is there to
/// answer, the command finds out first.
pub(super) fn ask(question: &str, output: &mut impl Write) -> io::Result<bool> {
    ask_from(question, &mut io::stdin().lock(), output)
}

/// [`ask`] with the answer read from `input`. Enter and the end of `input`
/// are a no; anything that is neither a yes nor a no is asked again.
pub(super) fn ask_from(
    question: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> io::Result<bool> {
    loop {
        write!(output, "{question} [y/N] ")?;
        output.flush()?;
        let mut answer = String::new();
        if input.read_line(&mut answer)? == 0 {
            return Ok(false);
        }
        let answer = answer.trim();
        if is_yes(answer) {
            return Ok(true);
        }
        if ["", "n", "no"]
            .iter()
            .any(|no| answer.eq_ignore_ascii_case(no))
        {
            return Ok(false);
        }
        writeln!(output, "enter y or n")?;
    }
}

pub(super) fn is_yes(answer: &str) -> bool {
    answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes")
}

#[cfg(test)]
#[path = "confirm_tests.rs"]
mod tests;
