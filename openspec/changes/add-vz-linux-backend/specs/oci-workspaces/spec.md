# Spec Delta

## MODIFIED Requirements

### Requirement: Offline local OCI input and guest selection
The system SHALL accept a self-contained local OCI image layout and select a Linux image whose architecture is that of the guest platform the selected backend declares (`amd64` for Linux x86-64, `arm64` for Linux aarch64), independently of host architecture. It SHALL NOT fetch network content. Registry references, tags and authentication are not supported by this slice.

#### Scenario: Offline layout
- **WHEN** a complete local layout containing an image for the guest platform is prepared without internet access
- **THEN** preparation succeeds without contacting a registry and selects that image for the controlled guest

#### Scenario: Omitted platform
- **WHEN** a manifest descriptor omits its platform
- **THEN** selection uses its size- and digest-verified configuration within the aggregate request budget, rejecting incompatible or ambiguous results

#### Scenario: Layout for another architecture
- **WHEN** the layout contains only an image for an architecture other than the guest platform's
- **THEN** preparation fails naming the required platform and publishes nothing
