use tokenizers::Tokenizer;
use xgrammar::{GrammarCompiler, GrammarMatcher, TokenizerInfo, get_bitmask_size};

use crate::engine::language_model::grammar::{
    GrammarConfig, GrammarError, engagement::GrammarEngagementState, thinking_budget::ThinkingBudget,
};

pub struct Grammar {
    bitmask_size: usize,
    matcher: Option<GrammarMatcher>,
    engagement_state: GrammarEngagementState,
    thinking_budget: Option<ThinkingBudget>,
    // Record exactly which tokens advanced XGrammar. Forced transition
    // tokens must not be rolled back from a matcher that never saw them.
    budget_matcher_history: Vec<bool>,
}

impl Grammar {
    pub fn new(
        config: &GrammarConfig,
        tokenizer: &Tokenizer,
        trigger_token_sequence: Option<Vec<u64>>,
        stop_token_ids: Option<&[i32]>,
    ) -> Result<Self, GrammarError> {
        let tokenizer_info =
            TokenizerInfo::from_huggingface(tokenizer, None, stop_token_ids).map_err(GrammarError::XGrammar)?;

        let bitmask_size = get_bitmask_size(tokenizer_info.vocab_size()) as usize;
        let compiler = GrammarCompiler::with_defaults(tokenizer_info);

        let compiled = match config {
            GrammarConfig::JsonSchema {
                schema,
                any_whitespace,
                indent,
                separators,
                strict_mode,
            } => {
                let separators_ref = separators.as_ref().map(|(a, b)| (a.as_str(), b.as_str()));
                compiler.compile_json_schema(schema, *any_whitespace, *indent, separators_ref, *strict_mode, None)?
            },
            GrammarConfig::Regex {
                pattern,
                print_converted_ebnf,
            } => {
                let compiled = compiler.compile_regex(pattern)?;
                if *print_converted_ebnf {
                    println!("{}", compiled.grammar());
                }
                compiled
            },
            GrammarConfig::BuiltinJson => compiler.compile_builtin_json_grammar(),
        };
        let matcher = GrammarMatcher::from_compiled_grammar(&compiled, true);

        let engagement_state = match trigger_token_sequence.filter(|sequence| !sequence.is_empty()) {
            Some(trigger_sequence) => GrammarEngagementState::Triggered {
                trigger_sequence,
                match_history: Vec::new(),
            },
            None => GrammarEngagementState::Always,
        };

        Ok(Self {
            bitmask_size,
            matcher: Some(matcher),
            engagement_state,
            thinking_budget: None,
            budget_matcher_history: Vec::new(),
        })
    }

    pub fn thinking_budget(
        budget: usize,
        tokenizer: &Tokenizer,
        end_sequence: Vec<u64>,
        forced_sequence: Vec<u64>,
    ) -> Self {
        Self {
            bitmask_size: tokenizer.get_vocab_size(true).div_ceil(u32::BITS as usize),
            matcher: None,
            engagement_state: GrammarEngagementState::Always,
            thinking_budget: Some(ThinkingBudget::new(budget, end_sequence, forced_sequence, tokenizer)),
            budget_matcher_history: Vec::new(),
        }
    }

    pub fn with_thinking_budget(
        mut self,
        budget: usize,
        tokenizer: &Tokenizer,
        end_sequence: Vec<u64>,
        forced_sequence: Vec<u64>,
    ) -> Self {
        self.thinking_budget = Some(ThinkingBudget::new(budget, end_sequence, forced_sequence, tokenizer));
        self
    }
}

impl Grammar {
    pub fn next_bitmask(
        &mut self,
        bitmask: &mut [u32],
    ) -> bool {
        assert!(bitmask.len() >= self.bitmask_size); // NOTE: tokenizer vocab can be smaller than model vocab

        if let Some(token_id) = self.thinking_budget.as_mut().and_then(ThinkingBudget::next_forced_token) {
            let token_id = token_id as usize;
            assert!(token_id / (u32::BITS as usize) < self.bitmask_size);
            bitmask.fill(0);
            bitmask[token_id / u32::BITS as usize] |= 1 << (token_id % u32::BITS as usize);
            return true;
        }

        if self.engagement_state.is_engaged()
            && let Some(matcher) = self.matcher.as_mut()
        {
            bitmask[self.bitmask_size..].fill(0);
            matcher
                .fill_next_token_bitmask(
                    bytemuck::cast_slice_mut(&mut bitmask[..self.bitmask_size]),
                    &[self.bitmask_size as i64],
                    0,
                )
                .expect("bitmask shape matches the tokenizer vocabulary")
        } else {
            bitmask.fill(u32::MAX);

            false
        }
    }

    pub fn accept_token(
        &mut self,
        token_id: u64,
    ) -> Result<(), GrammarError> {
        // The draft may propose a token before target sampling applies the mask.
        // Reject branches that do not follow the pending thinking transition.
        let forced_token = self.thinking_budget.as_mut().and_then(ThinkingBudget::next_forced_token);
        if forced_token.is_some_and(|forced| forced != token_id) {
            return Err(GrammarError::GrammarReject);
        }

        // Forced protocol markers are not part of the structured answer.
        // A terminated matcher likewise cannot accept further tokens.
        let mut matcher_advanced = false;
        if forced_token.is_none()
            && self.engagement_state.is_engaged()
            && let Some(matcher) = self.matcher.as_mut()
            && !matcher.is_terminated()
        {
            if !matcher.accept_token(token_id as i32) {
                return Err(GrammarError::GrammarReject);
            }
            matcher_advanced = true;
        }

        self.engagement_state.accept_token(token_id);
        if let Some(thinking_budget) = self.thinking_budget.as_mut() {
            self.budget_matcher_history.push(matcher_advanced);
            if thinking_budget.accept_token(token_id) {
                self.engagement_state.force_engage();
            }
        }
        Ok(())
    }

    pub fn rollback(
        &mut self,
        num_tokens: usize,
    ) {
        let num_grammar_tokens = self.engagement_state.rollback(num_tokens);
        let num_grammar_tokens = if let Some(thinking_budget) = self.thinking_budget.as_mut() {
            thinking_budget.rollback(num_tokens);
            let start = self.budget_matcher_history.len().saturating_sub(num_tokens);
            self.budget_matcher_history.drain(start..).filter(|advanced| *advanced).count()
        } else {
            num_grammar_tokens
        };

        if num_grammar_tokens > 0
            && let Some(matcher) = self.matcher.as_mut()
        {
            matcher
                .rollback(num_grammar_tokens as i32)
                .expect("cannot roll back more tokens than the grammar accepted");
        }
    }

    pub fn is_terminated(&self) -> bool {
        self.matcher.as_ref().is_some_and(GrammarMatcher::is_terminated)
    }
}

#[cfg(test)]
#[path = "../../../../unit/engine/language_model/grammar/grammar_test.rs"]
mod tests;
