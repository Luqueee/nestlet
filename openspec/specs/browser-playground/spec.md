# browser-playground Specification

## Purpose

Explore a browser shell from the landing, loaded only when the visitor powers it on.

## Requirements

### Requirement: On-demand browser playground
The landing SHALL offer an accessible power control after Local Labs without loading the external terminal by default.

#### Scenario: Power on
- **WHEN** the visitor presses Power on or the front-panel switch
- **THEN** the mini PC moves into its enclosure on the right and the terminal opens on the left, stacked on narrow screens
- **AND** a configured, available demo accepts interactive commands

#### Scenario: Power off
- **WHEN** either power control turns the session off, including during startup
- **THEN** the terminal frame is removed and the original view returns

#### Scenario: Limited capabilities
- **WHEN** WebGL or motion is unavailable
- **THEN** the controls remain usable without movement

#### Scenario: Missing terminal
- **WHEN** the terminal is unavailable
- **THEN** the section explains this and offers the local setup guide
