use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("{0}")]
    Message(String),
}

pub fn run_from_args() -> Result<(), CoreError> {
    println!("ryzentunerz-core bootstrap ok");
    Ok(())
}
