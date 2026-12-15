package nestlet_test

import (
	"context"
	"fmt"
	"log"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

// Boot a machine from a sealed system disk, run a command in it and seal the result as the next
// generation. It is compiled by `go vet` but not run: it needs a nestlet-host on a Unix socket.
func Example() {
	ctx := context.Background()

	client, err := nestlet.Dial("/run/nestlet/host.sock")
	if err != nil {
		log.Fatal(err)
	}
	defer client.Close()

	disk, err := client.OpenDisk(ctx, "base")
	if err != nil {
		log.Fatal(err)
	}
	machine, err := client.Builder("web"). // the name is optional and unique among live machines
						System(disk).
						Cpus(2).
						MemoryMiB(1024).
						Start(ctx)
	if err != nil {
		log.Fatal(err)
	}
	defer machine.Destroy(ctx) // idempotent

	result, err := machine.Exec(ctx, nestlet.Shell("uname -a"), nil) // Argv(...) runs without a shell
	if err != nil {
		log.Fatal(err)
	}
	fmt.Printf("%s", result.Stdout)

	if err := machine.Stop(ctx); err != nil {
		log.Fatal(err)
	}
	next, err := machine.Seal(ctx, "base-2") // a new generation of the disk
	if err != nil {
		log.Fatal(err)
	}
	fmt.Println(next.ID)
}
