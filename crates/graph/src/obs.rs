//! Control-only contract for an optional, separately distributed OBS importer.
//! No transport or OBS dependency is linked into LiuCast.
use crate::{Graph, GraphError};

pub const VERSION: u32 = 1;
pub const MAX_SCENE_BYTES: usize = 1024 * 1024;

pub enum Request<'a> {
    ImportSceneCollection { version: u32, json: &'a str },
}

pub enum Reply {
    Imported { version: u32, graph_json: String },
    Rejected { version: u32, reason: Rejection },
}

#[derive(Debug, Eq, PartialEq)]
pub enum Rejection {
    Version,
    Size,
    Unsupported,
    Unavailable,
    InvalidGraph(GraphError),
}

/// Implementations must run only on a control worker, with a deadline and
/// capped response reads. No frame, GPU handle, credential or plugin path.
pub trait Sidecar {
    fn exchange(&mut self, request: Request<'_>) -> Result<Reply, Rejection>;
}

pub fn import(sidecar: &mut impl Sidecar, json: &str) -> Result<Graph, Rejection> {
    if json.len() > MAX_SCENE_BYTES {
        return Err(Rejection::Size);
    }

    match sidecar.exchange(Request::ImportSceneCollection {
        version: VERSION,
        json,
    })? {
        Reply::Imported {
            version: VERSION,
            graph_json,
        } if graph_json.len() <= MAX_SCENE_BYTES => {
            Graph::from_json(&graph_json).map_err(Rejection::InvalidGraph)
        }
        Reply::Imported {
            version: VERSION, ..
        } => Err(Rejection::Size),
        Reply::Rejected {
            version: VERSION,
            reason,
        } => Err(reason),
        _ => Err(Rejection::Version),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_untrusted_sidecar_responses_before_returning_a_graph() {
        struct Fake<'a>(u32, &'a str);
        impl Sidecar for Fake<'_> {
            fn exchange(&mut self, request: Request<'_>) -> Result<Reply, Rejection> {
                assert!(matches!(
                    request,
                    Request::ImportSceneCollection {
                        version: VERSION,
                        ..
                    }
                ));
                Ok(Reply::Imported {
                    version: self.0,
                    graph_json: self.1.into(),
                })
            }
        }
        assert_eq!(
            import(&mut Fake(VERSION + 1, "{}"), "{}"),
            Err(Rejection::Version)
        );
        assert!(matches!(
            import(&mut Fake(VERSION, "{}"), "{}"),
            Err(Rejection::InvalidGraph(_))
        ));
        let expected = Graph::preset_local_mkv_1min();
        let json = expected.to_json().unwrap();
        assert_eq!(import(&mut Fake(VERSION, &json), "{}").unwrap(), expected);
    }
}
