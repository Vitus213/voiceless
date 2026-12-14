## Context

The job decoder handles several channel layouts, sample rates and extensible WAVs. The batch CLI accepts only native mono 16 kHz PCM16. Its cloud backend sends the entire original file, including metadata. Existing benchmark and recording callers expect raw little-endian bytes.

## Goals / Non-Goals

Share container traversal, bound intermediate buffers, preserve sample values, compatible error reporting and cloud retries. Keep the existing one-shot decoder, provider schema, queue semantics and public CLI.

## Decisions

Parse RIFF structure once in a private module using a buffered reader and relative seeks. Return raw format fields and data bounds. Each consumer owns its validation, so zero lengths, partial frames and extensible tags can keep their different meanings. A generic audio framework would also couple batch to resampling and FFmpeg.

Read only the PCM range for byte consumers. Feed the cloud encoder from the same opened file after validating it, encoding into one JSON string with a serialized model name. Reuse that immutable body across attempts. This keeps the existing poster contract and ensures retries cannot see changed file contents. Small job reads consume by position. The native non-resampled stream should have only one decoded buffer.

## Risks / Trade-offs

Cloud still needs one base64 request proportional to file size. Local SenseVoice still requires a complete float slice. Preserve the ability to read pipes without assuming a seekable file. Compare real CLI peak RSS and time against a loopback endpoint and verify identical source bytes, including when the first response requests a retry. Check short and malformed headers, padding, declared sizes, unsupported formats, resampling, skip and end-of-stream behavior.
