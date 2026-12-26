use pretty_assertions::assert_eq;

use super::*;

// Covers: a plan that is on screen whole leaves its scroll keys to the
// transcript, and a longer one takes them.
// Owner: plan view scroll policy
#[test]
fn only_a_plan_longer_than_its_page_scrolls() {
    for (paragraphs, scrolls) in [(1, false), (20, true)] {
        let mut plan = PlanView::new("a step\n\n".repeat(paragraphs));
        plan.frame(/*width*/ 40, /*height*/ 10, RequestKeys::Active);

        assert_eq!(
            plan.scroll(QuestionScroll::Pages(1)),
            scrolls,
            "{paragraphs} paragraphs"
        );
    }
}
