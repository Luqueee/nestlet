# documentation-pages Specification

## Purpose

Give visitors an ordered, copyable path from installing Nestlet to running a service, served by the landing itself.

## Requirements

### Requirement: Documentation pages
The site SHALL serve six prerendered documentation pages: `/docs`, `/docs/installation`, `/docs/first-machine`, `/docs/how-it-works`, `/docs/web-server` and `/docs/reference/machine-exec`.

#### Scenario: Open a page directly
- **WHEN** a visitor opens any of the six paths in a static build served by `npm run preview`
- **THEN** the page shows its own title and content without a running Nestlet host

#### Scenario: Reach the docs from the landing
- **WHEN** a visitor follows Documentation in the header or the quickstart link on the home page
- **THEN** they arrive at `/docs` or `/docs/installation` respectively

### Requirement: Navigate between pages
Every documentation page SHALL show the grouped page list with the current page in bold, a breadcrumb with its group, and links to the previous and next pages in reading order.

#### Scenario: Follow the reading order
- **WHEN** a visitor uses Next from Introduction until the last page
- **THEN** they visit the six pages in list order and the last page shows only Previous

#### Scenario: Narrow screen
- **WHEN** the visitor opens a page at 390 CSS pixels wide
- **THEN** the content fits without horizontal page scrolling and the page list stays reachable from a disclosure above the content

### Requirement: Page transitions
Moving between documentation pages, and between the home page and the documentation, SHALL animate without a full page reload while motion is allowed.

#### Scenario: Change docs page
- **WHEN** a visitor follows a link between two documentation pages
- **THEN** the header stays still, the page content fades and lifts in, and the new page starts at the top

#### Scenario: Leave or enter the docs
- **WHEN** a visitor follows Documentation from the home page, or a header link from the docs back to a home section
- **THEN** the page cross-fades and a section link lands on its section

#### Scenario: Reduced motion
- **WHEN** the visitor prefers reduced motion
- **THEN** the page changes without animation

### Requirement: Copy code
Every code block SHALL name its language and its file or terminal and offer a copy button.

#### Scenario: Copy shell commands
- **WHEN** a visitor copies a shell block that contains prompts and output
- **THEN** the clipboard receives only the commands, one per line, without prompts or output

#### Scenario: Copy source code
- **WHEN** a visitor copies a TypeScript or JSON block
- **THEN** the clipboard receives the code exactly as shown

#### Scenario: Insecure origin
- **WHEN** the page is served over plain HTTP from a LAN address, where the Clipboard API is unavailable
- **THEN** copying still works or the button reports that it failed
