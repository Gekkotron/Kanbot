//! The fake board of the review runner's tests: scripted cards and projects, recorded
//! comments, moves and token rows.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::{Value, json};

use super::board::Board;
use super::testutil::{URL, next};
use crate::domain::followup::FollowUp;
use crate::domain::review_usage::ReviewCall;

pub struct FakeBoard {
    pub cards: Mutex<VecDeque<Value>>,
    pub project: Mutex<VecDeque<Value>>,
    pub comments: Mutex<Vec<String>>,
    /// `(to, comment, expected_from)` of each move asked for.
    pub moves: Mutex<Vec<(String, String, String)>>,
    pub move_result: Mutex<Result<bool, String>>,
    /// Each call's tokens posted to the board.
    pub usage: Mutex<Vec<ReviewCall>>,
    /// Each follow-up card asked for.
    pub followups: Mutex<Vec<FollowUp>>,
    pub followup_result: Mutex<Result<(String, bool), String>>,
}

pub fn card(status: &str) -> Value {
    json!({
        "id": "T-001", "status": status, "archived_at": null, "project_id": "proj",
        "agent": null, "links": [{"type": "pr", "value": URL}],
    })
}

pub fn project(auto_merge: bool) -> Value {
    json!({"id": "proj", "path": "/repo", "auto_merge": auto_merge})
}

impl FakeBoard {
    pub(super) fn new() -> Self {
        FakeBoard {
            cards: Mutex::new(VecDeque::from([card("testing")])),
            project: Mutex::new(VecDeque::from([project(true)])),
            comments: Mutex::default(),
            moves: Mutex::default(),
            move_result: Mutex::new(Ok(true)),
            usage: Mutex::default(),
            followups: Mutex::default(),
            followup_result: Mutex::new(Ok(("T-002".into(), true))),
        }
    }
}

impl Board for FakeBoard {
    fn task(&self, _id: &str) -> Result<Value, String> {
        Ok(next(&mut self.cards.lock().unwrap()))
    }

    fn project(&self, _id: &str) -> Result<Value, String> {
        Ok(next(&mut self.project.lock().unwrap()))
    }

    fn comment(&self, _id: &str, text: &str) {
        self.comments.lock().unwrap().push(text.to_string());
    }

    fn move_to(&self, _id: &str, to: &str, comment: &str, from: &str) -> Result<bool, String> {
        self.moves
            .lock()
            .unwrap()
            .push((to.into(), comment.into(), from.into()));
        self.move_result.lock().unwrap().clone()
    }

    fn review_usage(&self, _id: &str, call: &ReviewCall) {
        self.usage.lock().unwrap().push(call.clone());
    }

    fn followup(&self, _id: &str, req: &FollowUp) -> Result<(String, bool), String> {
        self.followups.lock().unwrap().push(req.clone());
        self.followup_result.lock().unwrap().clone()
    }
}
