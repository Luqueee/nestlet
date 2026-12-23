# nestlet-net

The network of one machine, for the systems without `passt`: one process per machine, on the
[`gvisor-tap-vsock`](https://github.com/containers/gvisor-tap-vsock) library. Linux hosts do not
use it; on Linux it runs only in tests.

It has no arguments. It reads one JSON object from standard input:

```json
{
  "guest": "10.0.2.15/24",
  "gateway": "10.0.2.2",
  "forwards": [{ "host": "127.0.0.1:8080", "guest": 80 }],
  "qemu_socket": "/path/net.sock"
}
```

- `qemu_socket` is the path of the Unix socket it creates for one connection of QEMU
  (`-netdev stream`). `"datagram_fd": 3` takes its place where the machine sends one Ethernet frame
  per datagram, as Virtualization.framework does: the number of an inherited socket.
- `host` of a forward must be an IPv4 loopback address.
- An unknown field is an error.

It prints `ready` when it listens for the machine and on every forward. It exits with 0 when its
standard input closes or the machine disconnects, and with 1 and `nestlet-net: <reason>` on
standard error when it cannot start or uses more than 1 GiB of memory. The library limits neither
the flows nor the link addresses of a guest, so one that floods it loses its network until the
machine starts again.

The guest reaches the outside through the host's own connections, IPv4 only. The gateway answers
DNS with the resolver of the host, and DHCP. Nothing else of the gateway answers, and there is no
API to open a port. The guest cannot reach the loopback of the host: the library drops packets to
`127.0.0.0/8`, and packets to `0.0.0.0` or to any other service of the gateway go to `192.0.2.1`,
an address reserved for documentation. A service of the host that listens on its outside address
is reachable, like any other computer.

```sh
go vet ./... && go test ./...          # in this directory
cd scripts && bun run net:build        # in the repository: dist/net/<target>/ for macOS and Windows
```
