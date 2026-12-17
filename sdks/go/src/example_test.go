package nestlet_test

import (
	"context"
	"errors"
	"fmt"
	"log"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

// OpenLocal gives access to image and volume operations without exposing a socket.
func ExampleOpenLocal() {
	ctx := context.Background()
	client, err := nestlet.OpenLocal(ctx)
	if err != nil {
		log.Fatal(err)
	}
	image, loadErr := client.LoadImage(ctx, "/path/to/image.tar", nil)
	if err := errors.Join(loadErr, client.Close()); err != nil {
		log.Fatal(err)
	}
	fmt.Println(image.Digest)
}

// Start a local image, run a command and destroy it. This example is compiled but not run.
func Example() {
	ctx := context.Background()

	machine, err := nestlet.Start(ctx, "app:latest")
	if err != nil {
		log.Fatal(err)
	}

	result, runErr := machine.Exec(ctx, nestlet.Argv("uname", "-a"), nil)
	if err := errors.Join(runErr, machine.Destroy(ctx)); err != nil {
		log.Fatal(err)
	}
	fmt.Printf("%s", result.Stdout)
}
