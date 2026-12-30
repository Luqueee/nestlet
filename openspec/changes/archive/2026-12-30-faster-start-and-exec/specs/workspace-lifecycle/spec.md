## ADDED Requirements

### Requirement: Boot console reports only problems
A Linux guest that the host boots directly from a kernel SHALL be started so that the kernel writes errors and panics, but not informational messages, to its boot console. The guest SHALL still be able to read all kernel messages from the kernel log.

#### Scenario: Kernel panic during boot
- **WHEN** the kernel panics before the guest is ready on a machine whose console the host reads
- **THEN** the panic message reaches the boot console

#### Scenario: Normal boot
- **WHEN** a guest becomes ready without kernel errors
- **THEN** its boot console has no informational kernel messages and `dmesg` in the guest shows them

#### Scenario: Guest network setup fails
- **WHEN** the init of Nestlet's guest assets cannot configure the requested network
- **THEN** the host still receives that failure through the boot console
