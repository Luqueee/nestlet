// Machine IDs stay with the hardware as the box rearranges. Rows follow the physical layout.
export const labs = [
  {
    name: "Kubernetes",
    image: "/labs.webp",
    offlineImage: "/labs-worker-off.webp",
    layout: "One control plane above a switch and two workers below it.",
    title: "Take a worker offline.",
    description:
      "A deployment has two replicas, one on each worker. Stop a worker and see where Kubernetes schedules the replacement.",
    action: "Stop worker B",
    reset: "Reset workers",
    result:
      "Worker B is offline. The controller replaces the lost pod and the scheduler assigns it to Worker A.",
    nodes: [0, 1, 2],
    roles: ["Control plane", "Worker A", "Worker B"],
    idle: ["Ready", "1 pod", "1 pod"],
    active: ["Ready", "2 pods", "Offline"],
    routes: [
      [0, 1],
      [1, 0],
      [0, 2],
      [2, 0],
    ],
    experiment: [
      [0, 1],
      [1, 0],
    ],
    offline: 2,
  },
  {
    name: "Apache Kafka",
    image: "/labs-kafka.webp",
    layout: "One producer and consumer machine above a switch and three brokers below it.",
    title: "Follow a message.",
    description:
      "One client produces and consumes records. Follow a batch through a partition with three copies, one on each broker.",
    action: "Produce messages",
    reset: "Produce again",
    result:
      "Broker 01 accepts the batch. Brokers 02 and 03 fetch their copies, then the consumer reads the batch from the leader.",
    nodes: [0, 3, 1, 2],
    roles: ["Client", "Broker 01", "Broker 02", "Broker 03"],
    idle: ["Producer / consumer", "Leader", "Follower", "Follower"],
    active: ["Sent & received", "Appended", "Replicated", "Replicated"],
    routes: [
      [0, 3],
      [3, 1],
      [3, 2],
      [3, 0],
    ],
    experiment: [
      [0, 3],
      [3, 1],
      [3, 2],
      [3, 0],
    ],
    offline: null,
  },
  {
    name: "Redis Cluster",
    image: "/labs-redis.webp",
    offlineImage: "/labs-redis-off.webp",
    layout:
      "Two columns of three machines, with primaries on the left and replicas on the right, connected to a shared switch.",
    title: "Lose a primary.",
    description:
      "Three primaries share the keyspace. Each has a replica in the opposite column. What happens when the first primary goes offline?",
    action: "Trigger failover",
    reset: "Reset cluster",
    result:
      "The two remaining primaries elect Replica 01. It now serves the hash slots that belonged to Primary 01.",
    nodes: [0, 3, 1, 4, 2, 5],
    roles: ["Primary 01", "Replica 02", "Primary 02", "Replica 03", "Primary 03", "Replica 01"],
    idle: ["Serving", "In sync", "Serving", "In sync", "Serving", "In sync"],
    active: ["Offline", "In sync", "Serving", "In sync", "Serving", "Promoted to primary"],
    routes: [
      [0, 5],
      [1, 3],
      [2, 4],
    ],
    experiment: [
      [1, 5],
      [2, 5],
      [1, 3],
      [2, 4],
    ],
    offline: 0,
  },
] as const;

export type Lab = (typeof labs)[number];
