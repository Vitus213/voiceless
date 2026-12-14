# Spec Delta

## Purpose

Keep local recognition available while changing settings without loading another compatible decoder or applying stale settings.

## ADDED Requirements

### Requirement: Compatible offline resources

The daemon SHALL reuse compatible primary and preview decoders independently. It SHALL use the applied segment limit and hold leases for models required by that revision.

#### Scenario: Changing session settings
- **WHEN** a user changes segmentation or denoising and applies the saved revision
- **THEN** replay uses the new limit, the model list reflects the new denoiser requirement and a compatible primary remains resident

#### Scenario: Enabling and disabling fast previews
- **WHEN** a Qwen user enables or disables SenseVoice previews
- **THEN** the primary weights are shared and only needed preview resources are retained

#### Scenario: Incompatible options and forced reload
- **WHEN** device, model, supported hotwords or relevant thread count change, or a reload without a revision is requested
- **THEN** incompatible decoders are built afresh and a failed apply leaves the previous revision active

#### Scenario: Shared SenseVoice
- **WHEN** an automatic-language SenseVoice job requests the resident CPU preview with the same thread count or changes unsupported hotwords
- **THEN** it can use the resident decoder while a fixed-language job loads its own decoder
