//! Asking the human a question from inside a tool call.

use std::future::Future;
use std::pin::Pin;

/// A question for the human.
#[derive(Debug, Clone)]
pub struct AskRequest {
    pub question: String,
    pub options: Option<Vec<String>>,
}

/// Asks the human a question and returns their answer.
pub trait Asker: Send + Sync {
    fn ask<'a>(
        &'a self,
        request: &'a AskRequest,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>>;
}

/// Asks on stderr and reads the answer from stdin (blocking read moved off the async thread).
#[derive(Debug, Clone, Copy, Default)]
pub struct StdAsker;

impl Asker for StdAsker {
    fn ask<'a>(
        &'a self,
        request: &'a AskRequest,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>> {
        Box::pin(async move {
            let question = request.question.clone();
            let options = request.options.clone();
            tokio::task::spawn_blocking(move || {
                use std::io::{BufRead, Write};
                let mut stderr = std::io::stderr();
                let _ = writeln!(stderr, "\n[question] {question}");
                if let Some(options) = &options {
                    for (index, option) in options.iter().enumerate() {
                        let _ = writeln!(stderr, "  {}. {option}", index + 1);
                    }
                }
                let _ = write!(stderr, "> ");
                let _ = stderr.flush();
                let mut line = String::new();
                if std::io::stdin().lock().read_line(&mut line).is_err() {
                    return None;
                }
                parse_answer(&line)
            })
            .await
            .unwrap_or(None)
        })
    }
}

/// Trim one stdin line into an answer; an empty line means no answer.
fn parse_answer(line: &str) -> Option<String> {
    let answer = line.trim();
    if answer.is_empty() {
        None
    } else {
        Some(answer.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_line_is_no_answer() {
        assert_eq!(parse_answer("\r\n"), None);
        assert_eq!(parse_answer("   "), None);
    }

    #[test]
    fn an_answer_is_trimmed() {
        assert_eq!(
            parse_answer("  yes, continue \r\n"),
            Some("yes, continue".to_string())
        );
    }
}
