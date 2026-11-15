//! One model call, with its `chat` span.

use crate::observability::{capture_content, genai, spans};
use crate::ports::model::{ChatModel, Completion, ModelError, Request};
use tracing::Instrument;

pub(super) async fn call<M: ChatModel>(
    model: &M,
    request: &Request<'_>,
    output_type: &str,
) -> Result<Completion, ModelError> {
    let name = model.model();
    let span = spans::chat(model.provider_name(), &name, model.server(), output_type);
    if capture_content() {
        genai::record_input(&span, request.messages);
        genai::record_tool_definitions(&span, request.tools);
    }
    match model.complete(request).instrument(span.clone()).await {
        Ok(c) => {
            spans::record_completion(
                &span,
                &c.model,
                &c.response_id,
                &c.finish_reason,
                c.usage,
                c.tool_calls_from_text,
            );
            if capture_content() {
                genai::record_output(&span, &c.message, &c.finish_reason);
            }
            Ok(c)
        }
        Err(e) => {
            genai::record_error(&span, e.kind(), &e.to_string());
            Err(e)
        }
    }
}
