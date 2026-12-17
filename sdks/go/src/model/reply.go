package model

import "fmt"

// InvalidReply is the error for a host reply that does not have the shape the API promises.
func InvalidReply(what string) error { return fmt.Errorf("nestlet: host sent an invalid %s", what) }
