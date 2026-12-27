//! Bounded observations only. Never copy provider text, IDs or arbitrary finish reasons.
use super::*;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Terminal {
    pub context_sha256: String,
    pub published: usize,
    pub pending_targets: usize,
    pub protocol: String,
    pub finish: String,
    pub completed: bool,
    pub delta_bytes: usize,
    pub final_bytes: usize,
    pub tool_calls: usize,
    pub refusal: bool,
    pub messages: usize,
    pub final_answers: usize,
    pub output_text_parts: usize,
    pub terminal_received: bool,
    pub usage: Option<Usage>,
    pub empty_streak: u32,
}

impl Terminal {
    pub(super) fn observe(&mut self, d: &Decoder) {
        self.delta_bytes = d.delta_bytes;
        self.tool_calls = d.calls.len();
        self.refusal = d.refusal_seen || assistant_parts(&d.items).any(|p| p["type"] == "refusal");
        self.usage = d.usage.clone();
        self.terminal_received =
            d.finished || (d.protocol == Protocol::Responses && d.finish_reason.is_some());
        if self.terminal_received {
            if !d.finished {
                self.tool_calls = d
                    .items
                    .iter()
                    .filter(|item| item["type"] == "function_call")
                    .count();
            }
            self.output_text_parts = assistant_parts(&d.items)
                .filter(|p| p["type"] == "output_text")
                .count();
            self.final_bytes = if d.finished { d.text.len() } else { 0 };
            self.messages = d.items.iter().filter(|i| i["type"] == "message").count();
            self.final_answers = d
                .items
                .iter()
                .filter(|i| i["type"] == "message" && i["phase"] == "final_answer")
                .count();
        }
        self.finish = match d.finish_reason.as_deref() {
            Some(
                s @ ("stop"
                | "length"
                | "content_filter"
                | "tool_calls"
                | "response.failed"
                | "response.incomplete"
                | "max_output_tokens"
                | "error"),
            ) => s,
            Some(_) => "other",
            None if d.finished && d.protocol == Protocol::Responses => "completed",
            None if d.finished => "missing_finish",
            None => "interrupted",
        }
        .into();
    }

    pub(crate) fn settle(&mut self, previous: Option<&Self>, blank: bool, cancelled: bool) {
        if cancelled {
            self.finish = "cancelled".into();
            self.completed = false;
        } else if self.completed && blank && self.tool_calls == 0 && !self.refusal {
            self.empty_streak = previous
                .filter(|p| p.context_sha256 == self.context_sha256)
                .map_or(1, |p| p.empty_streak.saturating_add(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_shapes_do_not_leak_payloads_or_authorize_partial_output() {
        let mut d = Decoder::new(Protocol::Responses);
        d.accept(&json!({"type":"response.output_text.delta","delta":"private"}).to_string())
            .unwrap();
        let mut t = Terminal::default();
        t.observe(&d);
        assert_eq!((t.delta_bytes, t.final_bytes), (7, 0));
        assert_eq!(t.finish, "interrupted");
        assert!(d.accept(&json!({"type":"response.incomplete","response":{"output":[{"type":"function_call","arguments":"private"},{"type":"message","role":"assistant","content":[{"type":"output_text","text":"private"}]}],"usage":{"output_tokens":22},"incomplete_details":{"reason":"max_output_tokens"}}}).to_string()).is_err());
        t.observe(&d);
        assert!(!t.completed);
        assert_eq!(t.finish, "max_output_tokens");
        assert!(t.terminal_received);
        assert_eq!(
            (t.tool_calls, t.output_text_parts, t.final_bytes),
            (1, 1, 0)
        );
        assert_eq!(t.usage.as_ref().unwrap().output_tokens, Some(22));
        assert!(d.finish().is_err());
        let mut d = Decoder::new(Protocol::ChatCompletions);
        d.accept(
            &json!({"choices":[{"delta":{"refusal":"private"},"finish_reason":"private"}]})
                .to_string(),
        )
        .unwrap();
        d.accept("[DONE]").unwrap();
        t.observe(&d);
        assert_eq!(t.finish, "other");
        assert!(t.refusal);
        assert!(!serde_json::to_string(&t).unwrap().contains("private"));
        assert!(d.finish().is_err());
    }

    #[test]
    fn only_consecutive_matching_empty_turns_count() {
        let previous = Terminal {
            empty_streak: 9,
            context_sha256: "old".into(),
            ..Default::default()
        };
        for (cancelled, refusal, tool_calls, blank, expected) in [
            (false, false, 0, true, 1),
            (true, false, 0, true, 0),
            (false, true, 0, true, 0),
            (false, false, 1, true, 0),
            (false, false, 0, false, 0),
        ] {
            let mut t = Terminal {
                completed: true,
                refusal,
                tool_calls,
                context_sha256: "changed".into(),
                ..Default::default()
            };
            t.settle(Some(&previous), blank, cancelled);
            assert_eq!(t.empty_streak, expected);
            if cancelled {
                assert_eq!(t.finish, "cancelled");
                assert!(!t.completed);
            }
        }
    }
}
