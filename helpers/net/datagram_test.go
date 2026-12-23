//go:build unix

package main

import (
	"os"
	"syscall"
	"testing"
)

func TestDatagramConnection(t *testing.T) {
	pair, err := syscall.Socketpair(syscall.AF_UNIX, syscall.SOCK_DGRAM, 0)
	if err != nil {
		t.Fatal(err)
	}
	machine, helper := os.NewFile(uintptr(pair[0]), "machine"), os.NewFile(uintptr(pair[1]), "helper")
	defer machine.Close()
	h := start(t, `{"guest":"10.0.2.15/24","gateway":"10.0.2.2","datagram_fd":3}`+"\n", helper)
	helper.Close()
	h.waitReady(t)
	checkForgedPackets(t, func(frame []byte) error {
		_, err := machine.Write(frame)
		return err
	})
}
