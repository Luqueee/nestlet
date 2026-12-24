//go:build !linux || !amd64 || !cgo

package nestlet

import "errors"

func newEmbeddedConn(storageOptions) (clientConnection, error) {
	return nil, errors.New("nestlet: embedded runtime requires Linux x86-64 and cgo; use Dial or DialTCP for an external host: on macOS `nestlet daemon install` prints the socket for Dial")
}
