## MODIFIED Requirements

### Requirement: Machine inventory
The inventory SHALL show `NAME`, `STATUS`, `IMAGE`, `UPTIME` and `RESOURCES` in that order, using the ID when a name is absent. On a terminal, columns SHALL line up whatever the length of their content. Running and stopped SHALL be distinguishable with and without color. The changed columns and exact output SHALL be documented as an intentional compatibility change.

#### Scenario: Running and stopped machines
- **WHEN** inventory includes a running named machine and a stopped unnamed machine
- **THEN** the table has the specified column order, shows the running machine's uptime and available guest usage, uses the stopped machine's ID as its name and shows `—` for unavailable measurements and stopped uptime

#### Scenario: Long values
- **WHEN** a name or image is longer than its column header
- **THEN** every row and the header stay aligned on a terminal
