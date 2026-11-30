//! A tool in front of others (`Tool::fronts`, code mode's `only`, ADR
//! 0080): what the model is shown and may call directly when one exists.
//!
//! The design choice: fronting changes only the model's view. The fronted
//! tools stay in the catalog, so `definitions`, `get` and `call_with` (the
//! learning pass, a program's child calls) see them as before; only
//! `model_definitions` and `call_from_model`, what the agent uses, differ.

use super::Catalog;
use crate::tools::{Call, Ctx, Group, Output, Tool, ToolError, program_definition};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;

impl Catalog {
    /// What the model is shown for the enabled groups: `definitions`, unless
    /// a tool fronts others (`Tool::fronts`, code mode's `only`). Then the
    /// tools it fronts are left out and it carries their definitions in its
    /// own (`Tool::front_definition`), in its place.
    pub fn model_definitions<'a>(&self, enabled: impl IntoIterator<Item = &'a Group>) -> Vec<Value> {
        let enabled: BTreeSet<&Group> = enabled.into_iter().collect();
        let Some(front) = self.front() else { return self.definitions(enabled) };
        let tools = self.tools();
        let shown: Vec<&Arc<dyn Tool>> =
            enabled.iter().flat_map(|g| tools.iter().filter(move |t| t.group() == **g)).collect();
        let fronted: Vec<Value> =
            shown.iter().filter(|t| front.fronts(&****t)).map(|t| program_definition(&***t)).collect();
        let mut out = Vec::new();
        for t in shown {
            if Arc::ptr_eq(t, &front) {
                out.push(front.front_definition(&fronted));
            } else if !front.fronts(&**t) {
                out.push(t.definition());
            }
        }
        out
    }

    /// The first tool that fronts another, if any.
    fn front(&self) -> Option<Arc<dyn Tool>> {
        let tools = self.tools();
        tools.iter().find(|f| tools.iter().any(|t| !Arc::ptr_eq(f, t) && f.fronts(&**t))).cloned()
    }

    /// The name of the tool that fronts `name`, so a direct call to it is
    /// refused (`call_from_model`).
    pub fn fronted_by(&self, name: &str) -> Option<String> {
        let t = self.get(name)?;
        let front = self.front()?;
        (!Arc::ptr_eq(&t, &front) && front.fronts(&*t)).then(|| front.name().to_string())
    }

    /// `call_with` for a call the model made itself: a tool another fronts
    /// (`Tool::fronts`) is refused, with where to call it instead.
    pub async fn call_from_model(&self, ctx: &Ctx, call: &Call, name: &str, args: &str) -> Result<Output, ToolError> {
        if let Some(front) = self.fronted_by(name) {
            let msg =
                format!("{name} is not called directly this session: call it from {front}, as `tools.{name}(...)`");
            return Err(ToolError::new("fronted", msg));
        }
        self.call_with(ctx, call, name, args).await
    }
}
