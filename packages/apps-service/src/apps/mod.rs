use crate::core::app::AppModule;

pub mod assistant;
pub mod todo;

/// Returns every app module mounted by `apps-service`.
/// Add future apps here after implementing `AppModule` under `src/apps/<id>/`.
pub fn registered_apps() -> Vec<Box<dyn AppModule>> {
    vec![
        Box::new(todo::TodoApp),
        Box::new(assistant::AssistantApp::default()),
    ]
}
