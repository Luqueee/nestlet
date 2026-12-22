package nestlet

import "context"

// Connect creates a client with its own in-process runtime. The runtime starts on the first RPC.
// Dial and DialTCP explicitly connect to an external host instead.
func Connect(ctx context.Context) (*Client, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	conn, err := newEmbeddedConn()
	if err != nil {
		return nil, err
	}
	return newClient(conn, nil), nil
}
