## ADDED Requirements

### Requirement: Kept machines across a host restart
After a host stop and start, `nestlet ps` SHALL list a kept machine as `stopped`, `nestlet start` SHALL boot it again and `nestlet exec` SHALL enter it once it runs.

#### Scenario: Come back after a restart
- **WHEN** a user restarts the host service and then runs `nestlet ps`, `nestlet start box` and `nestlet exec box cat /marker`
- **THEN** the machine is listed as stopped, starts, and shows the file the earlier run wrote
