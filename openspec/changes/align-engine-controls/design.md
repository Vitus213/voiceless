# Design

## Context

The daemon accepts 1–60 seconds for GGUF and 1–25 for Sherpa. The web console currently shows the range minimum for unset values. A model change can silently keep an invalid upper bound in both clients.

## Goals / Non-Goals

Make configuration edits valid across model families while preserving optional settings, other draft edits and revision checks. Keep the daemon's validation and API intact.

## Decisions

Use the model family for limits and defaults. Render 30 or 15 seconds when unset without writing the setting. Cap an explicit longer duration only when the user selects Sherpa. Share selection logic between setup and settings in each client. Refresh model usage when the active engine changes. Avoid replacing unrelated controls during status updates.

## Risks / Trade-offs

Switching to Sherpa can shorten a saved duration. Show the updated value in settings and allow discarding before saving. Verify both selection entry points, an unchanged implicit default, a long explicit cap and persistence after reload.