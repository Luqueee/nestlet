# api-naming Specification

## Purpose

A predictable naming scheme, so that a new method has an obvious name and shape and a reader can tell whether a call creates, reads, lists, deletes or acts.

## Requirements

### Requirement: Resources and standard methods
Each resource (machine, volume, snapshot, image, workspace) SHALL be created, read, listed and deleted through methods named `CreateX`, `GetX`, `ListXs` and `DeleteX`, with a request message named after the method and the resource itself as the response, wherever the operation exists.

#### Scenario: A new resource operation
- **WHEN** a method that reads one volume is added
- **THEN** it is named `GetVolume` with `GetVolumeRequest`, returns `Volume`, and the design lint accepts the name and the messages

### Requirement: Actions are explicit custom methods
An operation that is not create, read, list or delete SHALL be a custom method named `VerbNoun`, with `VerbNounRequest` and `VerbNounResponse` messages, and SHALL NOT be folded into an update.

#### Scenario: Sealing a machine
- **WHEN** a method powers a machine off and publishes its disk
- **THEN** it is the custom method `SealMachine`, not a field change on an update

### Requirement: SDK names do not follow wire names
The names of the public SDK operations SHALL come from the `operation` annotation, so that renaming a wire method does not rename the SDK operation.

#### Scenario: Renaming a wire method
- **WHEN** `Start` is renamed to `CreateMachine` and the SDKs are regenerated
- **THEN** the TypeScript public API and its unit tests are unchanged

### Requirement: Naming rules are enforced, not disabled
The design lint rules for method, request and response naming SHALL be enabled, and any exception SHALL carry a written reason.

#### Scenario: A method that breaks the scheme
- **WHEN** a method is added as `FooBar` with a request named `Baz`
- **THEN** the design lint fails and names the method and the rule
