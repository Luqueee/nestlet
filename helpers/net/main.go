// Command nestlet-net serves the network of one machine: the outside through NAT, names through
// the resolver of the host, and the TCP forwards it is told about. It reads its configuration
// from standard input, writes "ready" once it serves, and ends when standard input closes or the
// machine goes. See README.md.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/netip"
	"os"
	"runtime/debug"
	"runtime/metrics"
	"time"

	"github.com/containers/gvisor-tap-vsock/pkg/types"
	"github.com/containers/gvisor-tap-vsock/pkg/virtualnetwork"
	"github.com/sirupsen/logrus"
)

const (
	gatewayMAC = "52:55:0a:00:02:02"
	// An address of a block reserved for documentation (RFC 5737): it never answers.
	nowhere = "192.0.2.1"
)

// The library keeps memory for every flow, name query and link address of a guest, and limits none
// of them. A guest that fills this much loses its network, not the memory of the host. A hundred
// fast downloads at once took 750 MiB.
var memoryLimit uint64 = 1 << 30

type config struct {
	Guest    netip.Prefix `json:"guest"`
	Gateway  netip.Addr   `json:"gateway"`
	Forwards []forward    `json:"forwards"`
	// Exactly one of the two says how the machine connects.
	QemuSocket string `json:"qemu_socket"`
	DatagramFD int    `json:"datagram_fd"`
}

type forward struct {
	Host  netip.AddrPort `json:"host"`
	Guest uint16         `json:"guest"`
}

func main() {
	if err := run(os.Stdin, os.Stdout); err != nil {
		fmt.Fprintln(os.Stderr, "nestlet-net:", err)
		os.Exit(1)
	}
}

func run(stdin io.Reader, ready io.Writer) error {
	// The libraries log what a guest does; a guest must not fill a log of the host.
	logrus.SetOutput(io.Discard)
	log.SetOutput(io.Discard)
	decoder := json.NewDecoder(stdin)
	decoder.DisallowUnknownFields()
	var c config
	if err := decoder.Decode(&c); err != nil {
		return fmt.Errorf("invalid configuration: %w", err)
	}
	settings, err := c.network()
	if err != nil {
		return fmt.Errorf("invalid configuration: %w", err)
	}
	network, err := virtualnetwork.New(settings)
	if err != nil {
		return err
	}
	serve, err := c.machine(network)
	if err != nil {
		return err
	}
	stopped := make(chan error, 3)
	go func() {
		_, _ = io.Copy(io.Discard, stdin)
		stopped <- nil
	}()
	go func() { stopped <- serve() }()
	go func() { stopped <- fillMemory() }()
	if _, err := fmt.Fprintln(ready, "ready"); err != nil {
		return err
	}
	return <-stopped
}

// fillMemory returns when the process uses more than memoryLimit.
func fillMemory() error {
	// Near the limit the collector runs more often, so garbage does not count as use.
	debug.SetMemoryLimit(int64(memoryLimit / 4 * 3))
	used := []metrics.Sample{{Name: "/memory/classes/total:bytes"}, {Name: "/memory/classes/heap/released:bytes"}}
	for {
		time.Sleep(100 * time.Millisecond)
		metrics.Read(used)
		if used[0].Value.Uint64()-used[1].Value.Uint64() > memoryLimit {
			return fmt.Errorf("the machine made it use more than %d MiB of memory", memoryLimit>>20)
		}
	}
}

// network is the configuration of the library. Its HTTP API is served nowhere, neither to the
// guest nor to the host.
func (c config) network() (*types.Configuration, error) {
	if !c.Guest.Addr().Is4() || !c.Guest.Contains(c.Gateway) {
		return nil, errors.New("guest and gateway must be IPv4 addresses of one subnet")
	}
	forwards := make(map[string]string, len(c.Forwards))
	for _, f := range c.Forwards {
		if !f.Host.Addr().Is4() || !f.Host.Addr().IsLoopback() || f.Guest == 0 {
			return nil, fmt.Errorf("forward %s to guest port %d: the host address must be IPv4 loopback and the port nonzero", f.Host, f.Guest)
		}
		forwards[f.Host.String()] = netip.AddrPortFrom(c.Guest.Addr(), f.Guest).String()
	}
	return &types.Configuration{
		MTU:               1500,
		Subnet:            c.Guest.Masked().String(),
		GatewayIP:         c.Gateway.String(),
		GatewayMacAddress: gatewayMAC,
		Forwards:          forwards,
		// The library drops packets to 127.0.0.0/8, but would dial these two for the guest:
		// connecting to 0.0.0.0 reaches the loopback of the host, and the address of the
		// gateway may be a machine of the host's own network.
		NAT: map[string]string{
			netip.IPv4Unspecified().String(): nowhere,
			c.Gateway.String():               nowhere,
		},
	}, nil
}

// machine prepares the connection of the one machine and returns what serves it until it ends.
func (c config) machine(network *virtualnetwork.VirtualNetwork) (func() error, error) {
	switch {
	case c.QemuSocket != "" && c.DatagramFD == 0:
		listener, err := net.Listen("unix", c.QemuSocket)
		if err != nil {
			return nil, err
		}
		return func() error {
			conn, err := listener.Accept()
			_ = listener.Close()
			if err != nil {
				return err
			}
			// It always ends in an error, also when the machine just stopped.
			_ = network.AcceptQemu(context.Background(), conn)
			return nil
		}, nil
	case c.QemuSocket == "" && c.DatagramFD > 0:
		file := os.NewFile(uintptr(c.DatagramFD), "machine")
		conn, err := net.FileConn(file)
		_ = file.Close()
		if err != nil {
			return nil, err
		}
		return func() error {
			_ = network.AcceptVfkit(context.Background(), conn)
			return nil
		}, nil
	default:
		return nil, errors.New("invalid configuration: name either qemu_socket or datagram_fd")
	}
}
