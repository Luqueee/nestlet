package main

import (
	"bufio"
	"bytes"
	"encoding/binary"
	"fmt"
	"io"
	"net"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/google/gopacket"
	"github.com/google/gopacket/layers"
)

const runHelper = "NESTLET_NET_TEST_RUN"

// The test program is also the helper, so every test drives a real process.
func TestMain(m *testing.M) {
	if os.Getenv(runHelper) != "" {
		memoryLimit = 64 << 20
		main()
		return
	}
	os.Exit(m.Run())
}

type helper struct {
	cmd    *exec.Cmd
	stdin  io.WriteCloser
	stdout *bufio.Reader
	stderr bytes.Buffer
}

func start(t *testing.T, config string, files ...*os.File) *helper {
	t.Helper()
	h := &helper{cmd: exec.Command(os.Args[0])}
	h.cmd.Env = append(os.Environ(), runHelper+"=1")
	h.cmd.ExtraFiles = files
	h.cmd.Stderr = &h.stderr
	h.cmd.WaitDelay = 5 * time.Second
	stdout, err := h.cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	h.stdout = bufio.NewReader(stdout)
	if h.stdin, err = h.cmd.StdinPipe(); err != nil {
		t.Fatal(err)
	}
	if err := h.cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = h.cmd.Process.Kill() })
	if _, err := io.WriteString(h.stdin, config); err != nil {
		t.Fatal(err)
	}
	return h
}

func (h *helper) waitReady(t *testing.T) {
	t.Helper()
	line, err := h.stdout.ReadString('\n')
	if err != nil || line != "ready\n" {
		_ = h.cmd.Wait()
		t.Fatalf("not ready: %q, %v: %s", line, err, h.stderr.String())
	}
}

func (h *helper) waitExit(t *testing.T) error {
	t.Helper()
	exited := make(chan error, 1)
	go func() { exited <- h.cmd.Wait() }()
	select {
	case err := <-exited:
		return err
	case <-time.After(10 * time.Second):
		t.Fatal("the helper did not end")
		return nil
	}
}

func socketConfig(socket, forwards string) string {
	return fmt.Sprintf(`{"guest":"10.0.2.15/24","gateway":"10.0.2.2","forwards":[%s],"qemu_socket":%q}`+"\n", forwards, socket)
}

func freePort(t *testing.T) int {
	t.Helper()
	listener, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	return listener.Addr().(*net.TCPAddr).Port
}

// socketPath is short: t.TempDir names the test, and a socket address holds about 100 bytes.
func socketPath(t *testing.T) string {
	t.Helper()
	dir, err := os.MkdirTemp("", "nn")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = os.RemoveAll(dir) })
	return filepath.Join(dir, "net.sock")
}

func TestInvalidConfigurationIsRefused(t *testing.T) {
	socket := socketPath(t)
	taken, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer taken.Close()
	for name, c := range map[string]struct{ config, want string }{
		"not JSON":      {"nothing\n", "invalid configuration"},
		"unknown field": {`{"guests":"10.0.2.15/24"}` + "\n", "unknown field"},
		"no addresses":  {`{"qemu_socket":"net.sock"}` + "\n", "one subnet"},
		"gateway outside the subnet": {
			`{"guest":"10.0.2.15/24","gateway":"10.0.3.2","qemu_socket":"net.sock"}` + "\n", "one subnet",
		},
		"IPv6": {`{"guest":"fd00::15/64","gateway":"fd00::2","qemu_socket":"net.sock"}` + "\n", "one subnet"},
		"forward on every address": {
			socketConfig(socket, `{"host":"0.0.0.0:8080","guest":80}`), "must be IPv4 loopback",
		},
		"forward on a public address": {
			socketConfig(socket, `{"host":"192.0.2.7:8080","guest":80}`), "must be IPv4 loopback",
		},
		"forward to no port": {socketConfig(socket, `{"host":"127.0.0.1:8080"}`), "port nonzero"},
		"forward on a taken port": {
			socketConfig(socket, fmt.Sprintf(`{"host":%q,"guest":80}`, taken.Addr())), taken.Addr().String(),
		},
		"no connection": {`{"guest":"10.0.2.15/24","gateway":"10.0.2.2"}` + "\n", "either qemu_socket or datagram_fd"},
		"two connections": {
			`{"guest":"10.0.2.15/24","gateway":"10.0.2.2","qemu_socket":"net.sock","datagram_fd":3}` + "\n",
			"either qemu_socket or datagram_fd",
		},
	} {
		t.Run(name, func(t *testing.T) {
			h := start(t, c.config)
			output, _ := io.ReadAll(h.stdout)
			err := h.waitExit(t)
			if err == nil || len(output) != 0 || !strings.Contains(h.stderr.String(), c.want) {
				t.Fatalf("exit %v, stdout %q, stderr %q; want an error with %q", err, output, h.stderr.String(), c.want)
			}
		})
	}
}

func TestEndsWithItsStandardInput(t *testing.T) {
	socket := socketPath(t)
	forward := fmt.Sprintf("127.0.0.1:%d", freePort(t))
	h := start(t, socketConfig(socket, fmt.Sprintf(`{"host":%q,"guest":80}`, forward)))
	h.waitReady(t)
	machine := dialMachine(t, socket)
	if conn, err := net.Dial("tcp4", forward); err != nil {
		t.Fatalf("the forward does not listen: %v", err)
	} else {
		conn.Close()
	}
	h.stdin.Close()
	if err := h.waitExit(t); err != nil {
		t.Fatalf("exit %v: %s", err, h.stderr.String())
	}
	if conn, err := net.Dial("tcp4", forward); err == nil {
		conn.Close()
		t.Fatal("the forward outlived the helper")
	}
	_ = machine.SetReadDeadline(time.Now().Add(5 * time.Second))
	if _, err := io.Copy(io.Discard, machine); os.IsTimeout(err) {
		t.Fatal("the connection of the machine outlived the helper")
	}
}

func TestEndsWithItsMachine(t *testing.T) {
	socket := socketPath(t)
	h := start(t, socketConfig(socket, ""))
	h.waitReady(t)
	dialMachine(t, socket).Close()
	if err := h.waitExit(t); err != nil {
		t.Fatalf("exit %v: %s", err, h.stderr.String())
	}
}

func TestForgedPacketsReachTheOutsideButNotTheLoopback(t *testing.T) {
	socket := socketPath(t)
	h := start(t, socketConfig(socket, ""))
	h.waitReady(t)
	machine := dialMachine(t, socket)
	checkForgedPackets(t, func(frame []byte) error { return writeFrame(machine, frame) })
}

// The host's own network may have a computer with the address of the gateway. Here it is the host.
func TestGatewayIsNoComputerOfTheHostsNetwork(t *testing.T) {
	outside := hostAddress(t)
	guest := outside.As4()
	guest[3] ^= 1
	service, err := net.Listen("tcp4", netip.AddrPortFrom(outside, 0).String())
	if err != nil {
		t.Fatal(err)
	}
	defer service.Close()
	reached := make(chan struct{}, 1)
	go func() {
		if conn, err := service.Accept(); err == nil {
			conn.Close()
			reached <- struct{}{}
		}
	}()
	socket := socketPath(t)
	h := start(t, fmt.Sprintf(`{"guest":"%s/24","gateway":%q,"qemu_socket":%q}`+"\n", netip.AddrFrom4(guest), outside, socket))
	h.waitReady(t)
	machine := dialMachine(t, socket)
	// The gateway does take the packets: it answers the second one, on its port for names.
	for _, port := range []int{service.Addr().(*net.TCPAddr).Port, 53} {
		if err := writeFrame(machine, forge(t, netip.AddrFrom4(guest).String(), outside.String(), port, false)); err != nil {
			t.Fatal(err)
		}
	}
	_ = machine.SetReadDeadline(time.Now().Add(5 * time.Second))
	if _, err := machine.Read(make([]byte, 64)); err != nil {
		t.Fatalf("the gateway did not answer: %v", err)
	}
	select {
	case <-reached:
		t.Fatal("a packet for the gateway reached the computer with its address")
	case <-time.After(500 * time.Millisecond):
	}
}

func TestEndsWhenItsMachineFillsTheMemory(t *testing.T) {
	socket := socketPath(t)
	h := start(t, socketConfig(socket, ""))
	h.waitReady(t)
	machine := dialMachine(t, socket)
	// Each port is one more flow. Writing fails once the helper is gone.
	for port := 1; port < 10000; port++ {
		if writeFrame(machine, forge(t, "10.0.2.15", "0.0.0.0", port, true)) != nil {
			break
		}
	}
	if err := h.waitExit(t); err == nil || !strings.Contains(h.stderr.String(), "MiB of memory") {
		t.Fatalf("exit %v: %s", err, h.stderr.String())
	}
}

func writeFrame(machine net.Conn, frame []byte) error {
	_, err := machine.Write(append(binary.BigEndian.AppendUint32(nil, uint32(len(frame))), frame...))
	return err
}

func dialMachine(t *testing.T, socket string) net.Conn {
	t.Helper()
	conn, err := net.Dial("unix", socket)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	return conn
}

// checkForgedPackets sends, as the guest, packets to the addresses that would reach a service of
// the loopback, and then the same packets to a service of the host's own address, which proves
// that packets sent like these arrive.
func checkForgedPackets(t *testing.T, send func([]byte) error) {
	t.Helper()
	outside := hostAddress(t)
	reached := make(chan string, 64)
	for _, address := range []string{"127.0.0.1", outside.String()} {
		tcp, err := net.Listen("tcp4", net.JoinHostPort(address, "0"))
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { tcp.Close() })
		udp, err := net.ListenPacket("udp4", net.JoinHostPort(address, "0"))
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { udp.Close() })
		go func() {
			for {
				conn, err := tcp.Accept()
				if err != nil {
					return
				}
				conn.Close()
				reached <- "tcp " + address
			}
		}()
		go func() {
			for {
				if _, _, err := udp.ReadFrom(make([]byte, 64)); err != nil {
					return
				}
				reached <- "udp " + address
			}
		}()
		targets := []string{address}
		if address == "127.0.0.1" {
			targets = []string{"127.0.0.1", "127.0.0.2", "0.0.0.0", "10.0.2.2"}
		}
		for _, target := range targets {
			for _, frame := range [][]byte{
				forge(t, "10.0.2.15", target, tcp.Addr().(*net.TCPAddr).Port, false),
				forge(t, "10.0.2.15", target, udp.LocalAddr().(*net.UDPAddr).Port, true),
			} {
				if err := send(frame); err != nil {
					t.Fatal(err)
				}
			}
		}
	}
	missing := map[string]bool{"tcp " + outside.String(): true, "udp " + outside.String(): true}
	deadline := time.After(10 * time.Second)
	// Forwarded packets race each other: after the last one expected, give the others a moment.
	var settled <-chan time.Time
	for {
		select {
		case what := <-reached:
			if strings.HasSuffix(what, "127.0.0.1") {
				t.Fatalf("a packet of the guest reached %s", what)
			}
			if delete(missing, what); len(missing) == 0 && settled == nil {
				settled = time.After(500 * time.Millisecond)
			}
		case <-settled:
			return
		case <-deadline:
			t.Fatalf("no packet reached %v", missing)
		}
	}
}

func hostAddress(t *testing.T) netip.Addr {
	t.Helper()
	// It sends nothing: it asks the system for the address it would use.
	conn, err := net.Dial("udp4", "192.0.2.1:9")
	if err != nil {
		t.Fatalf("the host has no route out: %v", err)
	}
	defer conn.Close()
	return conn.LocalAddr().(*net.UDPAddr).AddrPort().Addr()
}

// forge is an Ethernet frame of the guest with a TCP SYN, or a UDP datagram, for address:port.
func forge(t *testing.T, guest, address string, port int, datagram bool) []byte {
	t.Helper()
	gateway, _ := net.ParseMAC(gatewayMAC)
	ethernet := &layers.Ethernet{
		SrcMAC:       net.HardwareAddr{0x52, 0x54, 0, 0x12, 0x34, 0x56},
		DstMAC:       gateway,
		EthernetType: layers.EthernetTypeIPv4,
	}
	ip := &layers.IPv4{
		Version: 4, TTL: 64, Protocol: layers.IPProtocolTCP,
		SrcIP: net.ParseIP(guest), DstIP: net.ParseIP(address),
	}
	tcp := &layers.TCP{SrcPort: 40000, DstPort: layers.TCPPort(port), Seq: 1, SYN: true, Window: 65535}
	udp := &layers.UDP{SrcPort: 40000, DstPort: layers.UDPPort(port)}
	packet := []gopacket.SerializableLayer{ethernet, ip, tcp}
	if datagram {
		ip.Protocol = layers.IPProtocolUDP
		packet = []gopacket.SerializableLayer{ethernet, ip, udp, gopacket.Payload("forged")}
	}
	_ = tcp.SetNetworkLayerForChecksum(ip)
	_ = udp.SetNetworkLayerForChecksum(ip)
	buffer := gopacket.NewSerializeBuffer()
	options := gopacket.SerializeOptions{FixLengths: true, ComputeChecksums: true}
	if err := gopacket.SerializeLayers(buffer, options, packet...); err != nil {
		t.Fatal(err)
	}
	return buffer.Bytes()
}
