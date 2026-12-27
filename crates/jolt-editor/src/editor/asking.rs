// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lsp-impl/src/impl/features/highlightingCommon/LspHighlightingCache.kt.

//! Questions about an editor's text: asked a little after it has changed, and again if there was no answer.

use ropey::Rope;

use super::*;

/// `DaemonCodeAnalyzerSettings.AUTO_REPARSE_DELAY`.
pub(super) const DELAY: Duration = Duration::from_millis(300);
/// When to ask again after no answer, and how often.
const RETRY_DELAY: Duration = Duration::from_secs(1);
const RETRIES: usize = 5;

#[derive(Default)]
pub(super) struct Asking {
    /// The text last asked about.
    text: Option<Rope>,
    failures: usize,
    pub request: Option<gpui::Task<()>>,
}

impl Asking {
    /// Lets the same text be asked about again.
    pub fn restart(&mut self) {
        (self.text, self.failures) = (None, 0);
    }

    pub fn stop(&mut self) {
        (self.text, self.request) = (None, None);
    }

    /// The text to ask about, and after how long, unless it is the one asked about last.
    pub fn next(&mut self, text: &Rope) -> Option<(Rope, Duration)> {
        if self.text.as_ref().is_some_and(|asked| asked.is_instance(text)) {
            return None;
        }
        let delay = match self.text {
            _ if self.failures > 0 => RETRY_DELAY,
            Some(_) => DELAY,
            None => Duration::ZERO,
        };
        self.text = Some(text.clone());
        Some((text.clone(), delay))
    }

    /// Whether to ask again, as there was no answer.
    pub fn asks_again(&mut self, is_answered: bool) -> bool {
        if is_answered {
            self.failures = 0;
        }
        let again = !is_answered && self.failures < RETRIES;
        if again {
            self.failures += 1;
            self.text = None;
        }
        again
    }
}

impl Editor {
    /// Asks about the text shown, if it isn't the one asked about before, and shows the answer unless the text has changed
    /// meanwhile. There may be no one to ask.
    pub(super) fn ask_about_text<T: 'static>(
        &mut self,
        asking: fn(&mut Self) -> &mut Asking,
        ask: impl FnOnce(&mut App) -> Option<gpui::Task<Option<T>>> + 'static,
        show: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let shown = self.document.rope().clone();
        let Some((text, delay)) = asking(self).next(&shown) else { return };
        asking(self).request = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            // Who is asked hears of the text's last change first.
            let Ok(Some(asked)) = this.update(cx, |_, cx| ask(cx)) else { return };
            let answer = asked.await;
            this.update(cx, |this, cx| {
                if !text.is_instance(this.document.rope()) {
                    return;
                }
                if asking(this).asks_again(answer.is_some()) {
                    cx.notify();
                }
                if let Some(answer) = answer {
                    show(this, answer, cx);
                }
            })
            .ok();
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_asked_about_until_there_is_an_answer() {
        let (first, second) = (Rope::from_str("a"), Rope::from_str("b"));
        let mut asking = Asking::default();
        let delay = |asking: &mut Asking, text| asking.next(text).map(|(_, delay)| delay);
        assert_eq!(delay(&mut asking, &first), Some(Duration::ZERO));
        assert_eq!(delay(&mut asking, &first), None);
        assert_eq!(delay(&mut asking, &second), Some(DELAY));
        for _ in 0..RETRIES {
            assert!(asking.asks_again(false));
            assert_eq!(delay(&mut asking, &second), Some(RETRY_DELAY));
        }
        assert!(!asking.asks_again(false));
        assert_eq!(delay(&mut asking, &second), None);
        assert!(!asking.asks_again(true));
        assert_eq!(delay(&mut asking, &first), Some(DELAY));
        asking.restart();
        assert_eq!(delay(&mut asking, &first), Some(Duration::ZERO));
    }
}
