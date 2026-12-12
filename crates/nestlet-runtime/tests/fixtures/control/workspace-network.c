#include <arpa/inet.h>
#include <errno.h>
#include <net/if.h>
#include <netdb.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>

int main(int argc, char **argv) {
  if (argc != 3)
    return 2;
  if (!strcmp(argv[1], "dns-server")) {
    int server = socket(AF_INET, SOCK_DGRAM, 0);
    struct ifreq loopback = {0};
    strcpy(loopback.ifr_name, "lo");
    if (server < 0 || ioctl(server, SIOCGIFFLAGS, &loopback))
      return 12;
    loopback.ifr_flags |= IFF_UP;
    if (ioctl(server, SIOCSIFFLAGS, &loopback))
      return 12;
    struct timeval timeout = {.tv_sec = 10};
    struct sockaddr_in address = {.sin_family = AF_INET, .sin_port = htons(53)};
    inet_pton(AF_INET, "10.0.2.15", &address.sin_addr);
    if (server < 0 ||
        setsockopt(server, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout) ||
        bind(server, (struct sockaddr *)&address, sizeof address))
      return 12;
    if (write(STDOUT_FILENO, "ready\n", 6) != 6)
      return 8;
    unsigned char packet[512];
    struct sockaddr_in peer;
    socklen_t peer_len = sizeof peer;
    ssize_t n = recvfrom(server, packet, sizeof packet - 16, 0,
                         (struct sockaddr *)&peer, &peer_len);
    if (n < 0)
      return 11;
    static const unsigned char question[] = {7,   'f', 'i', 'x', 't', 'u', 'r',
                                             'e', 7,   'i', 'n', 'v', 'a', 'l',
                                             'i', 'd', 0,   0,   1,   0,   1};
    if (n != 12 + (ssize_t)sizeof question ||
        memcmp(packet + 12, question, sizeof question))
      return 13;
    packet[2] = 0x81;
    packet[3] = 0x80;
    packet[6] = 0;
    packet[7] = 1;
    static const unsigned char answer[] = {0xc0, 0x0c, 0, 1, 0,   1, 0, 0,
                                           0,    1,    0, 4, 192, 0, 2, 42};
    memcpy(packet + n, answer, sizeof answer);
    if (sendto(server, packet, n + sizeof answer, 0, (struct sockaddr *)&peer,
               peer_len) != n + (ssize_t)sizeof answer)
      return 14;
    close(server);
    return 0;
  }
  if (!strcmp(argv[1], "dns-unmount")) {
    sync();
    return umount("/run/nestlet-workspace") != 0;
  }
  if (!strcmp(argv[1], "dns-fallback")) {
    char contents[128] = {0};
    FILE *file = fopen("/etc/resolv.conf", "r");
    if (!file)
      return 20;
    size_t n = fread(contents, 1, sizeof contents - 1, file);
    int failed = ferror(file);
    fclose(file);
    return failed || !strstr(contents, "nameserver 10.0.2.3") || n == 0;
  }
  if (!strcmp(argv[1], "dns-existing") || !strcmp(argv[1], "dns-valid-link")) {
    if (!strcmp(argv[1], "dns-valid-link")) {
      char target[128];
      ssize_t n = readlink("/etc/resolv.conf", target, sizeof target);
      if (n != 8 || memcmp(target, "resolver", 8))
        return 21;
    }
    char contents[128] = {0};
    FILE *file = fopen("/etc/resolv.conf", "r");
    if (!file)
      return 20;
    size_t n = fread(contents, 1, sizeof contents - 1, file);
    fclose(file);
    static const char expected[] = "nameserver 192.0.2.99\n";
    return n != sizeof expected - 1 || memcmp(contents, expected, n);
  }
  if (!strcmp(argv[1], "dns-absent"))
    return access("/etc/resolv.conf", F_OK) == 0 || errno != ENOENT;
  if (!strcmp(argv[1], "dns-remove"))
    return unlink("/etc/resolv.conf") != 0;
  if (!strcmp(argv[1], "dns-dangling")) {
    char target[128];
    ssize_t n = readlink("/etc/resolv.conf", target, sizeof target);
    return n != 7 || memcmp(target, "missing", 7);
  }
  if (!strcmp(argv[1], "dns-resolve") || !strcmp(argv[1], "dns-forward")) {
    struct addrinfo hints = {.ai_family = AF_INET, .ai_socktype = SOCK_STREAM};
    struct addrinfo *result;
    if (getaddrinfo("fixture.invalid", NULL, &hints, &result))
      return 1;
    struct sockaddr_in *address = (struct sockaddr_in *)result->ai_addr;
    int matches = ntohl(address->sin_addr.s_addr) ==
                  (!strcmp(argv[1], "dns-forward") ? 0x0a000202 : 0xc000022a);
    freeaddrinfo(result);
    return matches ? 0 : 15;
  }
  int port = atoi(argv[2]);
  if (port < 1 || port > 65535)
    return 2;
  int client = socket(AF_INET, SOCK_STREAM, 0);
  struct timeval timeout = {.tv_sec = 3};
  struct sockaddr_in host = {.sin_family = AF_INET,
                             .sin_port = htons((unsigned short)port)};
  inet_pton(AF_INET, "10.0.2.2", &host.sin_addr);
  if (client < 0 ||
      setsockopt(client, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof timeout))
    return 3;
  int connected = connect(client, (struct sockaddr *)&host, sizeof host) == 0;
  int connect_error = errno;
  if (!strcmp(argv[1], "disabled")) {
    close(client);
    return !connected && connect_error == ENETUNREACH ? 0 : 4;
  }
  if (strcmp(argv[1], "server") || !connected)
    return 5;
  if (write(client, "outbound\n", 9) != 9)
    return 6;
  close(client);
  int server = socket(AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in guest = {.sin_family = AF_INET, .sin_port = htons(8080)};
  if (server < 0 || bind(server, (struct sockaddr *)&guest, sizeof guest) ||
      listen(server, 4))
    return 7;
  if (write(STDOUT_FILENO, "ready\n", 6) != 6)
    return 8;
  for (;;) {
    int peer = accept(server, NULL, NULL);
    if (peer < 0) {
      if (errno == EINTR)
        continue;
      return 9;
    }
    char request[256];
    ssize_t n = read(peer, request, sizeof request);
    if (n > 0) {
      static const char response[] = "HTTP/1.1 200 OK\r\nContent-Length: "
                                     "9\r\nConnection: close\r\n\r\nguest-ok\n";
      if (write(peer, response, sizeof response - 1) != sizeof response - 1)
        return 10;
    }
    close(peer);
  }
}
