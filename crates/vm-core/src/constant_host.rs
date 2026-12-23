//! The host the compiler works constants out on.
//!
//! A constant is built from literals, operators, lists, maps, records, sets, slices and `in`, so
//! this answers for lists and sets and nothing else. The compiler can then be built without what
//! `PortableHost` brings (files, compression, documents): the browser's compiler module stays
//! small.

use super::*;

/// Runs code that only builds and compares values, with the interpreter's results and errors.
pub struct ConstantHost {
    artifact: Arc<Artifact>,
    limits: VmLimits,
}

impl ConstantHost {
    pub fn new(artifact: Arc<Artifact>, limits: VmLimits) -> Self {
        Self { artifact, limits }
    }
}

fn unsupported(span: Span) -> RuntimeError {
    RuntimeError::new(
        "R_HOST_UNSUPPORTED",
        "this operation is not available where a constant is worked out",
        span,
    )
}

impl VmHost for ConstantHost {
    const VALUES_ONLY: bool = true;

    fn artifact(&self) -> &Arc<Artifact> {
        &self.artifact
    }

    fn limits(&self) -> VmLimits {
        self.limits
    }

    fn program_output_bytes(&self) -> usize {
        0
    }

    fn write_program_output(
        &mut self,
        _stream: OutputStream,
        _text: &str,
        span: Span,
    ) -> Result<(), RuntimeError> {
        Err(unsupported(span))
    }

    fn start_frame(
        &mut self,
        _index: usize,
        _args: Vec<Value>,
        _depth: usize,
        _budget: &Arc<Budget>,
        call_site: Option<Span>,
    ) -> Result<FrameStart, RuntimeError> {
        Err(unsupported(call_site.unwrap_or_default()))
    }

    fn host_op(&mut self, mut context: HostOpContext<'_>) -> Result<(), RuntimeError> {
        let limits = self.limits;
        if run_list_instruction(&mut context, &limits)?
            || run_collection_instruction(&mut context, &limits)?
        {
            return Ok(());
        }
        Err(unsupported(context.instruction.span))
    }
}
