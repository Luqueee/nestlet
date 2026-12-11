// A single static executable is used both in the host test and in the guest.
package main

import (
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/base64"
	"encoding/binary"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"math/big"
	"net"
	"net/http"
	"os"
	"strconv"
	"strings"
	"sync"
	"time"
)

func must(err error) {
	if err != nil {
		panic(err)
	}
}
func tcp() net.Listener { l, e := net.Listen("tcp4", "127.0.0.1:0"); must(e); return l }
func port(a net.Addr) int {
	_, p, e := net.SplitHostPort(a.String())
	must(e)
	n, e := strconv.Atoi(p)
	must(e)
	return n
}
func certificate() (tls.Certificate, string) {
	key, e := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	must(e)
	now := time.Now()
	template := &x509.Certificate{SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: "fixture.invalid"}, DNSNames: []string{"fixture.invalid"}, NotBefore: now.Add(-time.Hour), NotAfter: now.Add(time.Hour), KeyUsage: x509.KeyUsageDigitalSignature | x509.KeyUsageCertSign, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}, BasicConstraintsValid: true, IsCA: true}
	der, e := x509.CreateCertificate(rand.Reader, template, template, &key.PublicKey, key)
	must(e)
	encoded := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})
	keyBytes, e := x509.MarshalPKCS8PrivateKey(key)
	must(e)
	cert, e := tls.X509KeyPair(encoded, pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: keyBytes}))
	must(e)
	return cert, base64.StdEncoding.EncodeToString(encoded)
}
func host() {
	dnsAddress := "127.0.0.1:0"
	if os.Args[1] == "host-default-dns" {
		dnsAddress = "127.0.0.1:53"
	}
	dns, e := net.ListenPacket("udp4", dnsAddress)
	must(e)
	plain, secure, proxy := tcp(), tcp(), tcp()
	cert, ca := certificate()
	var mu sync.Mutex
	event := func(s string) { mu.Lock(); defer mu.Unlock(); fmt.Println(s) }
	go func() {
		b := make([]byte, 512)
		for {
			n, addr, e := dns.ReadFrom(b)
			if e != nil {
				return
			}
			if n < 17 {
				continue
			}
			end := 12
			for end < n && b[end] != 0 {
				end += int(b[end]) + 1
			}
			if end+5 > n || binary.BigEndian.Uint16(b[end+1:end+3]) != 1 {
				continue
			}
			name := string(b[12 : end+1])
			if name != "\x07fixture\x07invalid\x00" && name != "\x07default\x07fixture\x07invalid\x00" {
				continue
			}
			q := append([]byte(nil), b[:end+5]...)
			q[2] = 0x81
			q[3] = 0x80
			q[6] = 0
			q[7] = 1
			q[10] = 0
			q[11] = 0
			q = append(q, 0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4, 10, 0, 2, 2)
			_, _ = dns.WriteTo(q, addr)
			if name == "\x07default\x07fixture\x07invalid\x00" {
				event("DNS_DEFAULT")
			} else {
				event("DNS")
			}
		}
	}()
	handler := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/plain")
		_, _ = io.WriteString(w, "fixture-ok")
	})
	go func() { _ = http.Serve(plain, handler) }()
	go func() {
		_ = http.Serve(tls.NewListener(secure, &tls.Config{Certificates: []tls.Certificate{cert}, MinVersion: tls.VersionTLS12}), handler)
	}()
	go func() {
		_ = http.Serve(proxy, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.Method == http.MethodConnect {
				if r.Host != fmt.Sprintf("fixture.invalid:%d", port(secure.Addr())) {
					http.Error(w, "unexpected target", 400)
					return
				}
				upstream, e := net.DialTimeout("tcp", secure.Addr().String(), 3*time.Second)
				if e != nil {
					http.Error(w, "upstream", 502)
					return
				}
				defer upstream.Close()
				h, ok := w.(http.Hijacker)
				if !ok {
					return
				}
				client, rw, e := h.Hijack()
				if e != nil {
					return
				}
				defer client.Close()
				_ = client.SetDeadline(time.Now().Add(10 * time.Second))
				_, _ = rw.WriteString("HTTP/1.1 200 Connection Established\r\n\r\n")
				_ = rw.Flush()
				event("CONNECT")
				go func() { _, _ = io.Copy(upstream, rw) }()
				_, _ = io.Copy(client, upstream)
				return
			}
			if r.Method != "GET" || r.URL.Host != fmt.Sprintf("fixture.invalid:%d", port(plain.Addr())) {
				http.Error(w, "unexpected target", 400)
				return
			}
			event("HTTP")
			response, e := http.Get("http://" + plain.Addr().String() + r.URL.RequestURI())
			if e != nil {
				http.Error(w, "upstream", 502)
				return
			}
			defer response.Body.Close()
			w.WriteHeader(response.StatusCode)
			_, _ = io.Copy(w, response.Body)
		}))
	}()
	fmt.Printf("READY %d %d %d %d %s\n", port(dns.LocalAddr()), port(plain.Addr()), port(secure.Addr()), port(proxy.Addr()), ca)
	_, _ = io.Copy(io.Discard, io.LimitReader(os.Stdin, 1))
}
func defaultDNS() {
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	ips, err := net.DefaultResolver.LookupIP(ctx, "ip4", "default.fixture.invalid")
	must(err)
	if len(ips) != 1 || ips[0].String() != "10.0.2.2" {
		panic("unexpected default DNS result")
	}
	fmt.Println("guest-network-ok")
}
func guest() {
	if len(os.Args) != 8 {
		panic("usage: guest dns-port http-port https-port CA direct|proxy valid|invalid")
	}
	dnsPort, plainPort, securePort, ca, mode, valid := os.Args[2], os.Args[3], os.Args[4], os.Args[5], os.Args[6], os.Args[7]
	resolver := &net.Resolver{PreferGo: true, Dial: func(ctx context.Context, network, address string) (net.Conn, error) {
		return (&net.Dialer{Timeout: 3 * time.Second}).DialContext(ctx, "udp", "10.0.2.2:"+dnsPort)
	}}
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	ips, e := resolver.LookupIP(ctx, "ip4", "fixture.invalid")
	must(e)
	if len(ips) != 1 || ips[0].String() != "10.0.2.2" {
		panic("unexpected DNS result")
	}
	pemBytes, e := base64.StdEncoding.DecodeString(ca)
	must(e)
	roots := x509.NewCertPool()
	if !roots.AppendCertsFromPEM(pemBytes) {
		panic("invalid CA")
	}
	tlsConfig := &tls.Config{RootCAs: roots, MinVersion: tls.VersionTLS12}
	if valid == "invalid" {
		tlsConfig.ServerName = "wrong.invalid"
	} else if valid != "valid" {
		panic("invalid validation mode")
	}
	transport := &http.Transport{DialContext: (&net.Dialer{Timeout: 3 * time.Second, Resolver: resolver}).DialContext, TLSClientConfig: tlsConfig}
	if mode == "proxy" {
		transport.Proxy = http.ProxyFromEnvironment
	} else if mode != "direct" {
		panic("invalid proxy mode")
	}
	client := &http.Client{Transport: transport, Timeout: 5 * time.Second}
	for _, target := range []string{"http://fixture.invalid:" + plainPort + "/", "https://fixture.invalid:" + securePort + "/"} {
		response, err := client.Get(target)
		if strings.HasPrefix(target, "https:") && valid == "invalid" {
			var hostname x509.HostnameError
			if !errors.As(err, &hostname) {
				panic(fmt.Sprintf("expected hostname validation error, got %v", err))
			}
			continue
		}
		must(err)
		body, err := io.ReadAll(io.LimitReader(response.Body, 100))
		_ = response.Body.Close()
		must(err)
		if response.StatusCode != 200 || string(body) != "fixture-ok" {
			panic("unexpected HTTP response")
		}
	}
	fmt.Println("guest-network-ok")
}
func server() {
	listener, err := net.Listen("tcp4", "0.0.0.0:8080")
	must(err)
	fmt.Println("ready")
	must(http.Serve(listener, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodGet || r.URL.Path != "/api" {
			http.NotFound(w, r)
			return
		}
		_, _ = io.WriteString(w, "guest-ok\n")
	})))
}

func main() {
	if len(os.Args) < 2 {
		panic("mode required")
	}
	if os.Args[1] == "host" || os.Args[1] == "host-default-dns" {
		host()
		return
	}
	if os.Args[1] == "default-dns" {
		defaultDNS()
		return
	}
	if os.Args[1] == "guest" {
		guest()
		return
	}
	if os.Args[1] == "server" {
		server()
		return
	}
	panic("unknown mode")
}
