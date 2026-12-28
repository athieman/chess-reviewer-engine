//! Plain-language explanations of the engine's best move.
//!
//! The rules are deliberately simple and honest: they describe what the move
//! does in classical chess terms (checkmate, wins material, develops, casts,
//! keeps the advantage, ...) based on the evaluation gap and the move's shape.
//! Nothing pretends to deep positional understanding.

/// Is the turnaround story literally true: the side was LOSING before this
/// move (the position after the played move is negative for the mover) and
/// the best move puts them OVER 50% to win (a positive evaluation)? Only
/// then may an explanation say the move "turns the game around".
fn was_losing_and_now_winning(ctx: &ExplanationContext) -> bool {
    ctx.eval_best_cp > 0 && ctx.eval_played_cp.is_some_and(|cp| cp < 0)
}

/// Everything the explainer needs to describe why the engine's best move is
/// best. All evaluations are centipawns from the mover's perspective; mates
/// are normalised to ±9000+.
#[derive(Debug, Clone)]
pub struct ExplanationContext {
    /// SAN of the engine's best move (e.g. "Nf3", "Qxf7#", "O-O").
    pub best_san: String,
    /// Value of the position with the engine's best move.
    pub eval_best_cp: i32,
    /// Value after the move actually played (None on the final ply).
    pub eval_played_cp: Option<i32>,
    /// 1-based ply number of the move (used for opening-phase phrasing).
    pub ply: u32,
    /// SAN of the move actually played.
    pub played_san: String,
    /// Material change (centipawns, mover's perspective) caused by the move
    /// actually played; None when it cannot be determined. Lets the explainer
    /// say plainly when the played move gave material away.
    pub played_material_delta: Option<i32>,
    /// A concrete tactical fact about the best move — a winning capture,
    /// fork, pin, skewer, rescue, outpost, or open file (see
    /// [`super::tactics`]). When present it replaces the generic reasoning
    /// as the explanation's core.
    pub tactic: Option<String>,
    /// The tactical problem with the played move — the refutation it allows
    /// or the piece it leaves hanging (see
    /// [`super::tactics::played_move_problem`]). Replaces the generic
    /// "too costly" sentence when present.
    pub played_problem: Option<String>,
    /// SAN of the opponent's best reply after the played move, when known.
    /// A checking reply is worth naming in the tail sentence.
    pub reply_san: Option<String>,
    /// Whether the side that played the move was White (for naming the side
    /// in the tail sentence).
    pub mover_is_white: bool,
}

/// Qualitative word for an evaluation from one side's perspective; the
/// bands match the explainer's tone (no figures in user-facing text).
fn quality_word(cp: i32) -> &'static str {
    if cp >= 150 {
        "clearly better"
    } else if cp >= 50 {
        "somewhat better"
    } else if cp > -50 {
        "level"
    } else if cp > -150 {
        "somewhat worse"
    } else {
        "clearly worse"
    }
}

/// Why the played move is worse than the engine's choice, in words: the
/// direct comparison. The position is worth one thing with the best move and
/// less after the move played — say both, named, so the reader sees exactly
/// what the best move achieves that theirs does not. Plus the opponent's
/// checking reply when there is one.
fn slip_sentence(ctx: &ExplanationContext, played: &str) -> String {
    let side = if ctx.mover_is_white { "White" } else { "Black" };
    let before = quality_word(ctx.eval_best_cp);
    let after = quality_word(ctx.eval_played_cp.unwrap_or(0));
    let best = &ctx.best_san;
    // No period in the base string: the checking-reply clause slots in
    // before the sentence's single final period. (Embedding one here
    // produced "…after h3.." tails and a misplaced ".," when a check reply
    // was named.)
    let mut s = if before == after {
        format!(
            "{played} gave a little back: {side} was {before} with {best}, \
             but with less of it after {played}"
        )
    } else {
        format!(
            "{played} lets the advantage slip: {side} is {before} with {best}, \
             but {after} after {played}"
        )
    };
    if let Some(reply) = &ctx.reply_san {
        if reply.ends_with('+') {
            s.push_str(format!(", and {reply} comes with check").as_str());
        }
    }
    s.push('.');
    s
}

/// Concrete description of what a quiet (non-check, non-capture,
/// non-promotion, non-castling) best move does, keyed on the piece it moves
/// and which side of the ledger the position sits on. Replaces the old
/// blanket "seizes a decisive advantage", which said nothing and was false
/// in losing positions.
fn quiet_best_reason(best_san: &str, eval_best_cp: i32) -> String {
    let piece = match best_san.chars().next() {
        Some('N') => Some("knight"),
        Some('B') => Some("bishop"),
        Some('R') => Some("rook"),
        Some('Q') => Some("queen"),
        Some('K') => Some("king"),
        // Pawn moves (and anything unrecognized): speak of the position,
        // not of a piece standing on a square.
        _ => None,
    };
    match piece {
        Some(piece) => {
            if eval_best_cp >= 100 {
                format!("keeps the {piece} where it does the most work and holds the upper hand")
            } else if eval_best_cp <= -100 {
                "is the most resilient defense and keeps the game alive".to_string()
            } else {
                format!("keeps the {piece} on its strongest square")
            }
        }
        None => {
            if eval_best_cp >= 100 {
                "improves the position and holds the upper hand".to_string()
            } else if eval_best_cp <= -100 {
                "is the most resilient defense and keeps the game alive".to_string()
            } else {
                "improves the position".to_string()
            }
        }
    }
}

impl ExplanationContext {
    /// Centipawns the played move lost versus the best move.
    pub fn loss_cp(&self) -> Option<i32> {
        self.eval_played_cp
            .map(|played| (self.eval_best_cp - played).max(0))
    }
}

/// Explanation for a brilliant move: the classification already established
/// that the engine's best move is quiet, gives up material, and stays sound
/// (the opponent's best reply cannot equalise). Say that plainly, in common
/// chess terms, without centipawn figures.
pub fn explain_brilliant_move(best_san: &str) -> String {
    format!(
        "The best move is {best_san} — a sound sacrifice: material is given up, \
         yet the position stays sound because the opponent's best reply cannot \
         equalize. That is what makes it brilliant rather than merely good."
    )
}

/// Generate a short, plain-language explanation of the engine's best move.
pub fn explain_best_move(ctx: &ExplanationContext) -> String {
    let loss = ctx.loss_cp().unwrap_or(0);
    let is_capture = ctx.best_san.contains('x');
    let is_promotion = ctx.best_san.contains('=');
    let reason = if ctx.best_san.ends_with('#') {
        "delivers checkmate".to_string()
    } else if let Some(tactic) = &ctx.tactic {
        // A named tactic beats any generic reasoning.
        tactic.clone()
    } else if ctx.best_san.ends_with('+') && loss >= 150 && was_losing_and_now_winning(ctx) {
        "gives check to seize the initiative and turn the game around".to_string()
    } else if ctx.best_san.ends_with('+') {
        "gives check to keep the initiative".to_string()
    } else if ctx.best_san == "O-O" || ctx.best_san == "O-O-O" {
        // Castling never captures: it must not claim material gains no
        // matter how large the played move's loss is.
        "casts the king to safety and brings a rook into the game".to_string()
    } else if loss >= 400 && ctx.eval_best_cp >= 300 {
        "converts the winning advantage decisively".to_string()
    } else if loss >= 400 && (is_capture || is_promotion) {
        "punishes the mistake and wins material or the game".to_string()
    } else if loss >= 400 {
        // A quiet best move cannot claim a material win — and "turns the
        // game around" only when the story is literally true: the side was
        // losing before this move and the move puts it over 50%.
        if was_losing_and_now_winning(ctx) {
            "punishes the mistake and turns the game around".to_string()
        } else {
            "punishes the mistake".to_string()
        }
    } else if is_capture && loss >= 120 {
        "wins material with the capture".to_string()
    } else if is_promotion && loss >= 120 {
        "promotes and gains decisive material".to_string()
    } else if loss >= 120 {
        // A quiet best move: describe what it concretely does instead of a
        // vague "decisive advantage" (which was also wrong when the engine
        // is already losing).
        quiet_best_reason(&ctx.best_san, ctx.eval_best_cp)
    } else if ctx.ply <= 24
        && (ctx.best_san.starts_with('N') || ctx.best_san.starts_with('B'))
    {
        "develops a piece toward the center".to_string()
    } else if ctx.eval_best_cp >= 150 {
        "keeps a strong advantage and maintains the pressure".to_string()
    } else if ctx.eval_best_cp <= -150 {
        "is the most resilient defense and keeps the game alive".to_string()
    } else {
        "keeps the position under control and preserves the best chances".to_string()
    };

    let mut text = format!(
        // SAN stays in its notationally correct form ("b5", "axb5"); the
        // app and the speech converters handle display and pronunciation.
        "The best move is {} because it {}.",
        ctx.best_san,
        reason
    );

    if loss > 0 {
        // Qualitative only: no centipawn figures in user-facing text. A
        // named tactical problem ("allows Qxd4, winning a knight") beats
        // the general sentences; otherwise describe how the evaluation
        // actually moved.
        let played = &ctx.played_san;
        if let Some(problem) = &ctx.played_problem {
            text.push_str(format!(" {played} {}.", problem).as_str());
        } else if matches!(ctx.played_material_delta, Some(delta) if delta <= -100) {
            text.push_str(format!(" {played} gave material away.").as_str());
        } else {
            // slip_sentence ends its own sentence.
            text.push_str(format!(" {}", slip_sentence(ctx, &played)).as_str());
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(best_san: &str, eval_best: i32, eval_played: Option<i32>, ply: u32, played: &str) -> ExplanationContext {
        ExplanationContext {
            best_san: best_san.into(),
            eval_best_cp: eval_best,
            eval_played_cp: eval_played,
            ply,
            played_san: played.into(),
            played_material_delta: None,
            tactic: None,
            played_problem: None,
            reply_san: None,
            mover_is_white: false,
        }
    }

    #[test]
    fn checkmate_phrasing() {
        let text = explain_best_move(&ctx("Qxf7#", 9001, Some(30), 9, "Qd3"));
        assert!(text.contains("checkmate"), "{text}");
    }

    #[test]
    fn material_win_phrasing() {
        let text = explain_best_move(&ctx("Rxe8", 400, Some(50), 22, "Qd2"));
        assert!(text.contains("wins material"), "{text}");
    }

    #[test]
    fn development_phrasing() {
        let text = explain_best_move(&ctx("Nf3", 20, Some(-10), 5, "h3"));
        assert!(text.contains("develops"), "{text}");
    }

    #[test]
    fn castling_phrasing() {
        let text = explain_best_move(&ctx("O-O", 30, Some(10), 12, "Be3"));
        assert!(text.contains("casts"), "{text}");
    }

    #[test]
    fn castling_never_claims_material() {
        // Whatever the loss, castling captures nothing: no material claims.
        for (best, played) in [("O-O", "Qd3"), ("O-O-O", "Nf3")] {
            let text = explain_best_move(&ctx(best, 50, Some(-400), 18, played));
            assert!(text.contains("casts"), "{text}");
            assert!(!text.contains("material"), "castling claimed material: {text}");
        }
    }

    #[test]
    fn quiet_best_move_does_not_claim_regaining_material() {
        let text = explain_best_move(&ctx("Nf3", 60, Some(-200), 20, "Qd3"));
        assert!(!text.contains("regains"), "{text}");
        assert!(!text.contains("wins material"), "{text}");
    }

    #[test]
    fn loss_sentence_describes_the_evaluation_swing() {
        // White was somewhat better and the bad move leaves it clearly
        // worse: the tail says exactly that.
        let mut c = ctx("Nf3", 50, Some(-280), 18, "badmove");
        c.mover_is_white = true;
        let text = explain_best_move(&c);
        // The mover is White, so the sentence names White and the exact
        // bands it moved through.
        assert!(
            text.contains("badmove lets the advantage slip: White is somewhat better with Nf3, but clearly worse after badmove."),
            "{text}"
        );
        assert!(!text.to_lowercase().contains("centipawn"), "{text}");
    }

    #[test]
    fn checking_reply_is_named_in_the_tail() {
        let mut c = ctx("Nf3", 100, Some(20), 18, "h3");
        c.mover_is_white = true;
        c.reply_san = Some("Qh4+".into());
        let text = explain_best_move(&c);
        // The clause slots in before the single final period, not after a
        // period already in the sentence.
        assert!(
            text.ends_with("but level after h3, and Qh4+ comes with check."),
            "{text}"
        );
        assert!(!text.contains(",."), "{text}");
        assert!(!text.contains(".."), "{text}");
    }

    #[test]
    fn slip_tail_ends_with_exactly_one_period() {
        // Regression: the base sentence used to embed its own period and
        // slip_sentence appended another, so every quiet-positional-loss
        // explanation ended in "..".
        let mut c = ctx("Nf3", 50, Some(-100), 18, "h3");
        c.played_material_delta = Some(0);
        let text = explain_best_move(&c);
        assert!(text.ends_with("but somewhat worse after h3."), "{text}");
        assert!(!text.contains(".."), "{text}");
        // The same-band variant too.
        let mut c = ctx("Nf3", 80, Some(60), 18, "h3");
        c.mover_is_white = true;
        let text = explain_best_move(&c);
        assert!(text.ends_with("but with less of it after h3."), "{text}");
        assert!(!text.contains(".."), "{text}");
    }

    #[test]
    fn same_band_loss_says_the_margin_shrank() {
        // 80 -> 60 stays inside the "somewhat better" band: no transition
        // claim is possible, so the sentence says the margin shrank.
        let mut c = ctx("Nf3", 80, Some(60), 18, "h3");
        c.mover_is_white = true;
        let text = explain_best_move(&c);
        assert!(text.contains("gave a little back"), "{text}");
        assert!(!text.contains("lets the advantage slip"), "{text}");
    }

    #[test]
    fn brilliant_explanation_uses_sacrifice_terminology() {
        let text = explain_brilliant_move("Bxf7");
        assert!(text.contains("sound sacrifice"), "{text}");
        assert!(text.contains("Bxf7"), "{text}");
        assert!(!text.to_lowercase().contains("centipawn"), "{text}");
        assert!(!text.contains('0'), "no figures allowed: {text}");
    }

    #[test]
    fn turnaround_claim_requires_losing_before_and_winning_after() {
        // Losing before the move (the played move left the mover worse off)
        // and the best move over 50%: the claim is literally true.
        let text = explain_best_move(&ctx("Nf3", 60, Some(-400), 20, "Qd3"));
        assert!(text.contains("turns the game around"), "{text}");
        // The best move still leaves the mover at or below 50%: no claim.
        let text = explain_best_move(&ctx("Nf3", 0, Some(-500), 20, "Qd3"));
        assert!(!text.contains("turns the game around"), "{text}");
        assert!(text.contains("punishes the mistake"), "{text}");
    }

    #[test]
    fn checking_turnaround_claim_requires_losing_before() {
        // Down before the move, check recovers: the full claim stands.
        let text = explain_best_move(&ctx("Qh5+", 60, Some(-200), 20, "Qd3"));
        assert!(text.contains("turn the game around"), "{text}");
        // Not losing before the move: the check only keeps the initiative —
        // there is nothing to turn around.
        let text = explain_best_move(&ctx("Qh5+", 300, Some(100), 20, "Qd3"));
        assert!(!text.contains("turn the game around"), "{text}");
        assert!(text.contains("keep the initiative"), "{text}");
    }

    #[test]
    fn named_tactic_beats_generic_reasoning() {
        let mut c = ctx("Bb5", 60, Some(-200), 20, "Qd3");
        c.tactic = Some("pins the knight to the queen".into());
        let text = explain_best_move(&c);
        assert!(
            text.contains("because it pins the knight to the queen"),
            "{text}"
        );
        // The tactic also outranks the capture-shape wording.
        let mut c = ctx("Rxe5", 60, Some(-200), 20, "Qd3");
        c.tactic = Some("wins a pawn".into());
        let text = explain_best_move(&c);
        assert!(text.contains("because it wins a pawn"), "{text}");
    }

    #[test]
    fn quiet_loss_names_the_piece_not_a_vague_advantage() {
        // The old blanket "seizes a decisive advantage" is gone: the reason
        // now says what the piece does.
        let text = explain_best_move(&ctx("Nb3", 60, Some(-120), 20, "Qd3"));
        assert!(text.contains("knight"), "{text}");
        assert!(!text.contains("decisive advantage"), "{text}");
    }

    #[test]
    fn quiet_loss_in_a_winning_position_holds_the_upper_hand() {
        let mut c = ctx("Re1", 250, Some(100), 30, "Qd2");
        c.eval_best_cp = 250;
        let text = explain_best_move(&c);
        assert!(text.contains("rook"), "{text}");
        assert!(text.contains("upper hand"), "{text}");
    }

    #[test]
    fn quiet_loss_in_a_losing_position_never_claims_an_advantage() {
        // Engine is down material and the played move loses more: the reason
        // must describe resilience, not a nonexistent advantage.
        let text = explain_best_move(&ctx("Qb1", -300, Some(-450), 40, "Qxd5"));
        assert!(text.contains("resilient defense"), "{text}");
        // No winning-side claims anywhere in the explanation.
        assert!(!text.contains("decisive"), "{text}");
        assert!(!text.contains("upper hand"), "{text}");
        assert!(!text.contains("strong advantage"), "{text}");
    }

    #[test]
    fn pawn_moves_keep_notationally_correct_case() {
        // The explanations use SAN as written ("b5", "axb5"); display and
        // the speech converters own presentation and pronunciation.
        let text = explain_best_move(&ctx("Nf3", 50, Some(-280), 18, "b5"));
        assert!(text.contains("b5 lets the advantage slip"), "{text}");
        let text = explain_best_move(&ctx("a4", 50, Some(-200), 18, "Qd3"));
        assert!(text.contains("The best move is a4"), "{text}");
        let text = explain_best_move(&ctx("Nf3", 50, Some(-100), 18, "b5"));
        assert!(text.contains("The best move is Nf3"), "{text}");
    }

    #[test]
    fn named_problem_with_the_played_move_beats_generic_sentences() {
        let mut c = ctx("Nf3", 50, Some(-280), 18, "Qd3");
        c.played_problem = Some("allows Qxd4, winning a knight".into());
        let text = explain_best_move(&c);
        assert!(
            text.contains("Qd3 allows Qxd4, winning a knight."),
            "{text}"
        );
        assert!(!text.contains("lets the advantage slip"), "{text}");
    }

    #[test]
    fn played_move_that_gave_material_is_called_out() {
        let mut c = ctx("Nf3", 60, Some(-280), 18, "Bxf7");
        c.played_material_delta = Some(-100);
        let text = explain_best_move(&c);
        assert!(text.contains("gave material away"), "{text}");
        // The general sentence is replaced by the concrete one.
        assert!(!text.contains("lets the advantage slip"), "{text}");
    }

    #[test]
    fn quiet_positional_loss_describes_the_evaluation_swing() {
        // No material change and no tactic: the tail names the bands the
        // evaluation moved through instead of a generic platitude.
        let mut c = ctx("Nf3", 50, Some(-100), 18, "h3");
        c.played_material_delta = Some(0);
        let text = explain_best_move(&c);
        assert!(
            text.contains("h3 lets the advantage slip: Black is somewhat better with Nf3, but somewhat worse after h3."),
            "{text}"
        );
        assert!(!text.contains("gave material away"), "{text}");
    }
}
