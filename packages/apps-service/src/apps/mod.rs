use crate::core::app::AppModule;
use assistant::runtime::SharedSupervisor;

pub mod assistant;
pub mod context;
pub mod files;
pub mod links;
pub mod llm;
pub mod notes;
pub mod push_rules;
pub mod report;
pub mod todo;

#[cfg(test)]
mod test_support;

/// Returns every app module mounted by `apps-service`.
/// Add future apps here after implementing `AppModule` under `src/apps/<id>/`.
pub fn registered_apps() -> Vec<Box<dyn AppModule>> {
    // The assistant and the apps that run one-off DSH turns share a single
    // DSH runtime, so they share one supervisor.
    let supervisor = SharedSupervisor::default();
    vec![
        Box::new(todo::TodoApp),
        Box::new(assistant::AssistantApp::with_shared_supervisor(
            supervisor.clone(),
        )),
        Box::new(report::ReportApp::with_shared_supervisor(supervisor)),
        Box::new(files::FilesApp),
        Box::new(links::LinksApp),
        Box::new(notes::NotesApp),
        Box::new(llm::LlmApp::default()),
        Box::new(context::ContextApp),
        Box::new(push_rules::PushRulesApp),
    ]
}
