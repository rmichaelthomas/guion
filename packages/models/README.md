# models

Calling large-language-model HTTP APIs from Guion: the Anthropic Messages API, and the
OpenAI-compatible chat completions API that many other providers and local servers also speak.
Written in Guion over `std:http`, with no outside library. It needs Guion 0.18.0 or later.

**What has been checked.** The tests send requests to a local stand-in server
(`fixtures/server.py`), over plain HTTP and, for streams, over TLS, and read answers shaped after the examples and field lists in the
documentation listed below. **The package has never called a real API.** The OpenAI-compatible
side has not been tried against any particular provider or local server.

```
import "pkg:models/src/lib.gu"

fn main() -> Int:
    let client = anthropic_client(unwrap(anthropic_env_key()))
    let request = request_user(model_request(args()[0], 1024), "What is the capital of France?")
    match model_complete(client, request):
        Ok(response):
            print(response.text)
            return 0
        Err(failure):
            eprint(f"{failure.code}: {failure.message}")
            return 1
```

You always pass the model id; the package holds no default. Ids shown in the documentation on the
day it was read include `claude-opus-5-6` (Anthropic) and `gpt-6.2-sol`
(OpenAI). `live_ask.gu`, `live_stream.gu` and `live_tools.gu` are complete programs.

## Grants

The package cannot know your server, so it declares `network = ["*"]`, and your own `guion.toml`
grants the real one:

```toml
[network]
hosts = ["api.anthropic.com"]       # every call, streamed or not
timeout_ms = 600000                 # default 15000, too short for many answers
max_request_bytes = 8388608         # default 1 MiB; images need more
# max_response_bytes = 16777216     # the longest answer that is not streamed (this is the default)
# max_stream_bytes = 67108864       # the longest stream (this is the default)

[environment]
variables = ["ANTHROPIC_API_KEY"]   # only for anthropic_env_key

[record]
redact = ["ANTHROPIC_API_KEY"]      # keeps the key's value off recorded tapes
```

A non-streaming call waits the smaller of `client.timeout_ms` and `[network].timeout_ms`. A stream
has no total deadline: the answer has to begin within `client.connect_timeout_ms` and
`client.idle_timeout_ms` together (10000 and 30000 by default), and after that nothing may be silent
for longer than `client.idle_timeout_ms`. `[network].timeout_ms` shortens each of these waits that is
longer, so a model that is quiet for 15 seconds needs it raised. An error about a wait or a size that
the project limits names the line to change.

## Keys

- A client holds its key inside a function value, so printing a client, or writing it to a file or
  JSON, does not compile (`E_FN_NOT_SERIALIZABLE`).
- The key is sent as `Authorization: Bearer ...` (both APIs accept it). Recorded tapes write
  `<redacted>` for its value, and a replay does not depend on it.
- Errors are scrubbed: where a server repeats the key, the message says `<key>`.
- A key with a space or control character is refused before sending, without showing it.
- A key is not sent over plain `http` to another machine unless `client.allow_plain_http` is set.
- Two things the package cannot prevent. A tape records the value of every environment variable the
  program read, unless `[record] redact` names it. And a header you add in `client.headers` is written
  to tapes unless its name says that it is secret (`x-api-key`, anything ending in `-key`, `-token` or
  `-secret`, and the like: the rule is in the reference, under recording).

## Surface

**Client.** `anthropic_client(key)`, `openai_client(key)`, `model_client(format, base_url, key)`
(`format` is `"anthropic"` or `"openai"`; `key` may be `""` for a server that needs none),
`anthropic_env_key()`, `openai_env_key()`. Change settings with `set`:
`set client.max_retries = 0`. The base URL of the openai format includes `/v1`
(`/chat/completions` is added); the anthropic one does not (`/v1/messages` is added).

**Request.** `model_request(model, max_tokens)`, then `request_system`, `request_user`,
`request_user_parts` (with `text_part`, `image_part(media_type, bytes)`, `image_url_part`),
`request_assistant`, `request_reply(response)`, `request_tool(name, description, json_schema)`,
`request_tool_results`. Fields set with `set`: `temperature`, `stop_sequences`, `tool_choice`
(`"auto"`, `"none"`, `"any"`, or `"tool"` with `tool_name`), `output_schema` and `output_name` (a
JSON schema the answer must follow), `extra` (more members of the request body, such as
`thinking` or `output_config.effort`). `model_request_body` shows what would be sent.

**Answer.** `model_complete(client, request)` returns a `ModelResponse`: `text`, `refusal`,
`tool_calls`, `stop`, `stop_raw`, `usage`, `message` (the turn to send back) and `raw` (the whole
JSON). `model_parse_response` and `model_parse_error` read a body you already have.

**Tools.** `model_run_tools(client, request, handlers, max_steps)` runs a
`Map[Text, fn(Json) -> Result[Text, Text]]` until the model stops. `Err` from a handler, an
unknown name and unreadable arguments go back to the model as failed calls. Tools run only when
the answer stopped for them. `run.finished` is false when `max_steps` model calls were not enough.
`model_tool_results(response, handlers)` is the one step, for your own loop.

**Streaming.** `model_stream(client, request)`, then `model_next(stream)` until the event's kind is
`"done"`, then `model_stream_response(stream)`. Kinds are `text`, `thinking`, `tool_start`,
`tool_input` and `done`. Keep the stream that each step returns. `model_stream_close` ends one
early. `model_stream_each(client, request, on_event)` does the loop for you. `sse_new` and
`sse_feed` parse server-sent events on their own.

```
var stream = model_stream(client, request)?
while true:
    let step = model_next(stream)?
    set stream = step.stream
    if step.event.kind == "done":
        break
    if step.event.kind == "text":
        print(step.event.text)
let response = model_stream_response(stream)?
```

**Errors.** `ModelError` has `code`, `status`, `error_type` (the provider's), `message`,
`retry_after_ms` (-1 when none) and `request_id`. Codes: `E_MODEL_HTTP`, `E_MODEL_RATE_LIMIT`,
`E_MODEL_OVERLOADED`, `E_MODEL_TIMEOUT`, `E_MODEL_NETWORK`, `E_MODEL_DENIED`,
`E_MODEL_MALFORMED`, `E_MODEL_TOO_LARGE`, `E_MODEL_STREAM`, `E_MODEL_REQUEST`, `E_MODEL_KEY`,
`E_MODEL_STEPS`.

**Retries.** 429, 500, 502, 503, 504 and 529 are retried up to `client.max_retries` times
(default 2), waiting what `retry-after-ms` or `retry-after` (whole seconds) says, or
`retry_base_ms` doubled each time. `x-should-retry` overrides. No retry when the server asks for
longer than `retry_max_ms` (the error carries the wait), or for a reached spend cap. A request
that got no answer (a timeout, a broken connection) is not sent again, since it may have been
carried out. A stream is retried only on an error status, before anything of it was handed out;
an error event inside a stream is returned.

## Differences to know

- Anthropic removed `temperature` in API version `2026-10-21`, which this package sends by default.
  Setting it gives `E_MODEL_REQUEST`; set `client.api_version = "2023-06-01"` for a model that
  still takes it. Newer Anthropic models also refuse `tool_choice` `any` and `tool`.
- `usage.input_tokens` leaves out cached tokens in the anthropic format and includes them in the
  openai one.
- The openai format sends `max_completion_tokens` and asks streams for usage; for a server that
  knows only `max_tokens` or refuses `stream_options`, set `client.openai_max_tokens_field` and
  `client.openai_stream_usage`.
- With `output_schema`, the openai format asks for `strict` output, which wants
  `additionalProperties: false` and every property in `required`.
- No proxy and no HTTP/2. `client.extra_ca_pem`, an authority to trust besides the built-in ones, is
  for streams only. Server-side tools, batches, files,
  audio and token counting are not modelled (`extra` and `raw` reach some of it).

## Documentation read

All on 2026-12-31.

Anthropic, `platform.claude.com/docs/en/`:
- `build-with-claude/streaming`
- `api/messages/create`
- `api/errors`
- `api/versioning`
- `manage-claude/api-keys`
- `agents-and-tools/tool-use/handle-tool-calls`
- `build-with-claude/structured-outputs`

OpenAI, `developers.openai.com/`:
- `api/reference/resources/chat` (read as a summary of its first 200000 characters, so the
  openai fixtures follow its field descriptions rather than copied examples; it documents no error
  event inside a stream, and the package's handling of one is a guess)
- `api/docs/guides/error-codes` (it shows no whole error body)

## Tests

`guion test tests.gu` needs no network: request bodies, answers, retry rules, the
address checks, and the event-stream reader with its input cut at every position. `cargo test -p guion-cli --test
models_package` runs `fixtures/check.gu` against `fixtures/server.py` (needs `python3`).
