# distributed-labs Specification

## Purpose

Illustrate three distributed systems in one reconfigurable enclosure.

## Requirements

### Requirement: Interactive topology preview
Local Labs SHALL provide three simulated experiments without launching services.

#### Scenario: Stop a Kubernetes worker
- **WHEN** a visitor stops one of two workers under one control plane
- **THEN** the worker goes offline and the remaining worker takes the workload; restarting restores the preview

#### Scenario: Produce Kafka messages
- **WHEN** a visitor selects Apache Kafka and produces messages
- **THEN** one client sends to a partition leader, the record replicates to two other brokers and the client reads it; the experiment can be replayed

#### Scenario: Trigger Redis failover
- **WHEN** a visitor selects Redis Cluster and triggers failover
- **THEN** two columns of three PCs share a wider switch and a replica takes over from the failed primary until reset

#### Scenario: Reconfigure the box
- **WHEN** a visitor changes labs, including mid-transition
- **THEN** the latest selected topology settles with one cable per node, animated rerouting and no offscreen playback
- **AND** keyboard input, reduced motion and unavailable WebGL retain the topology and readable experiment outcomes
