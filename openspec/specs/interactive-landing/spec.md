# interactive-landing Specification

## Purpose

Let contributors iterate on the Nestlet home page without editing the shared design.

## Requirements

### Requirement: Independent landing preview
The landing SHALL support local development and production builds from `web/` without a runtime, an SDK build or access to Doop.

#### Scenario: Iterate independently
- **WHEN** a contributor runs `npm ci` and `npm run dev` in `web/` and edits the cube geometry
- **THEN** the local preview reflects the change without reading or writing Doop

#### Scenario: Preview production output
- **WHEN** a contributor runs `npm run build` and serves the result with `npm run preview`
- **THEN** opening `/` displays the Nestlet hero without a running Nestlet host

### Requirement: Explore the cube
The home page SHALL center a light industrial enclosure containing three pale mini PCs stacked directly on its floor, above the headline “Think inside the box.” and a description of disposable local Linux microVMs.

#### Scenario: View on desktop or mobile
- **WHEN** the visitor opens `/` at 390 or 1440 CSS pixels wide
- **THEN** the entire cube and headline are visible without horizontal scrolling and the documentation, repository and local setup links reach their corresponding destinations

#### Scenario: No manual rotation
- **WHEN** a visitor drags with a mouse or touch
- **THEN** the cube does not rotate in response to dragging, does not capture the pointer and leaves touch scrolling available

#### Scenario: Subtle pointer response
- **WHEN** a mouse moves across the page without dragging and motion is allowed
- **THEN** the view eases by up to three degrees horizontally and 1.6 degrees vertically around the initial angle and settles back when the pointer leaves, without continuous idle rotation

#### Scenario: Clear first view
- **WHEN** the hero appears on standard or high density displays
- **THEN** the cube reserves its space without visible loading text and fades in after the first frame is ready, without blur or animation under reduced motion

#### Scenario: Reduced motion or unavailable graphics
- **WHEN** the visitor prefers reduced motion or 3D rendering cannot start
- **THEN** the visitor sees a still view without automatic motion and can read the text and use the links

### Requirement: Compare local environments

The homepage SHALL explain disposable machines and distinguish local measurements from general performance guarantees.

#### Scenario: Compare environments on desktop or mobile

- **WHEN** a visitor follows the Why Nestlet link or scrolls below the hero
- **THEN** three white mini PCs and one comparison combining measurements and behavior for Docker, Nestlet and Debian 13 are readable without WebGL or horizontal page scrolling
- **AND** the five-run startup means distinguish first output from login, and disk labels distinguish writable layers from an installation

#### Scenario: View the stack close-up

- **WHEN** WebGL is available and motion is allowed
- **THEN** the close-up uses the hero’s Three.js mini PCs with a subtle change of angle on scroll, otherwise a local still preserves the composition

### Requirement: Explore the agent workspace
The homepage SHALL illustrate the proposed Docker Compose workflow with one mini PC that opens as the visitor scrolls, without executing any commands or claiming runtime support.

#### Scenario: Open and close the machine
- **WHEN** a desktop or mobile visitor scrolls down through the section and back up
- **THEN** the lid rises above the circuit board and stays connected to the base by corner guides while API (Node.js), Database (PostgreSQL) and Cache (Redis) separate inside the box with aligned labels
- **AND** scrolling back seats all three modules before the lid closes

#### Scenario: Smooth wheel and touch input
- **WHEN** the visitor scrolls in discrete steps or reverses direction mid-animation
- **THEN** the machine moves through intermediate frames toward the latest scroll position without queuing earlier steps, and stops rendering once settled

#### Scenario: Static alternative
- **WHEN** reduced motion is requested or WebGL is unavailable
- **THEN** the expanded machine and all three labels remain visible without animation or extra scroll distance

### Requirement: Explore local labs
The homepage SHALL present a conceptual local cluster after the agent workspace without starting real services.

#### Scenario: Inspect the hardware
- **WHEN** a visitor reaches Local Labs
- **THEN** the cube contains one mini PC above a matching-width switch and two below it, with a perforated lid, two banks of eight ports, four uplinks and three outward-curving cables connecting adjacent ports in one bank to the three nodes

#### Scenario: Choose a lab
- **WHEN** the visitor selects Kubernetes, Apache Kafka or Redis Cluster using a pointer or keyboard
- **THEN** the experiment, node roles and illustrated traffic reflect the choice, with no animation outside the viewport and an equivalent still diagram for reduced motion or unavailable WebGL
