//! The mention that is being written in a text field: which one it is, and
//! how a name takes its place. The composers of the desktop and of the phone
//! ask here.

use lurq::components::TextInputController;

use crate::{commands::Command, model::MentionQuery, view_model::ShellModel};

/// Tells the owner of the state which mention is being written at `caret`
/// in `text`, when that is not what it holds already.
pub(crate) fn follow_mention(model: &ShellModel, text: &str, caret: usize) {
    let query = MentionQuery::at(text, caret);
    let held = model.mention_now();
    match (&query, &held) {
        (None, None) => return,
        (Some(query), Some(held)) => {
            if *query == held.query {
                return;
            }
            // What found nobody finds nobody when more is typed behind
            // it, and a list that was closed stays closed for its
            // mention: nothing to ask again.
            if held.rows.is_empty()
                && query.start == held.query.start
                && query.text.starts_with(&held.query.text)
            {
                return;
            }
        }
        _ => {}
    }
    model.dispatch(Command::SetMentionQuery(query));
}

/// Tells the owner of the state which mention is being written where the
/// caret of `input` stands now: after a key was released, after a press in
/// the text.
pub(crate) fn follow_caret(model: &ShellModel, input: &TextInputController) {
    // A field that is not on show, or in the middle of an input method's
    // composition, says nothing about its caret.
    let Ok(selection) = input.selection() else {
        return;
    };
    let text = model.draft_signal().get_untracked();
    // A selection is not a place a mention is written at. A press that took
    // nothing leaves an empty one at the caret.
    let caret = if selection
        .anchor
        .is_some_and(|anchor| anchor != selection.caret)
    {
        usize::MAX
    } else {
        selection.caret
    };
    follow_mention(model, &text, caret);
}

/// Takes a row of the mention list, the chosen one or the one at `place`,
/// and puts the caret behind the name.
pub(crate) fn pick_mention(model: &ShellModel, input: &TextInputController, place: Option<usize>) {
    let Some(picker) = model.mention_now() else {
        return;
    };
    let Some(row) = picker.rows.get(place.unwrap_or(picker.selected)) else {
        return;
    };
    let draft = model.draft_signal().get_untracked();
    let (_, caret) = picker.query.complete(&draft, &row.name);
    model.dispatch(Command::PickMention(place));
    // The text is the new one by now. A field that is not on show, or in
    // the middle of an input method's composition, keeps its caret.
    let _ = input.select(caret, caret);
}
