#include <arpa/inet.h>
#include <errno.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int listener(int type, int port)
{
    int fd = socket(AF_INET, type, 0), reuse = 1;
    struct sockaddr_in address = { .sin_family = AF_INET, .sin_port = htons(port),
                                   .sin_addr.s_addr = htonl(INADDR_LOOPBACK) };
    if (fd < 0 || (type == SOCK_STREAM && setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &reuse, sizeof reuse)) ||
        bind(fd, (struct sockaddr *)&address, sizeof address) ||
        (type == SOCK_STREAM && listen(fd, 1))) {
        perror("probe listener");
        exit(1);
    }
    return fd;
}

static int receive_exact(int fd, void *data, size_t length)
{
    size_t received = 0;
    while (received < length) {
        ssize_t n = recv(fd, (char *)data + received, length - received, 0);
        if (n < 0 && errno == EINTR)
            continue;
        if (n <= 0)
            return -1;
        received += (size_t)n;
    }
    return 0;
}

int main(int argc, char **argv)
{
    static const unsigned char question[] = {4,'t','e','s','t',7,'i','n','v','a','l','i','d',0,0,1,0,1};
    static const unsigned char answer[] = {0xc0,0x0c,0,1,0,1,0,0,0,0,0,4,10,0,2,2};
    static const char request[] = "GET / HTTP/1.0\r\n\r\n";
    static const char response[] = "HTTP/1.0 200 OK\r\nContent-Length: 10\r\n\r\nfixture-ok";
    struct pollfd fds[2];
    struct sockaddr_in peer;
    socklen_t peer_len = sizeof peer;
    unsigned char buf[512];
    pid_t child;
    time_t deadline;
    int status, done = 0, success = 0, dns_sent = 0;
    ssize_t n;

    if (argc != 3) {
        fprintf(stderr, "usage: %s kernel initramfs\n", argv[0]);
        return 2;
    }
    fds[0] = (struct pollfd){ .fd = listener(SOCK_DGRAM, 38445), .events = POLLIN };
    fds[1] = (struct pollfd){ .fd = listener(SOCK_STREAM, 38446), .events = POLLIN };
    child = fork();
    if (child < 0) { perror("fork"); return 1; }
    if (!child) {
        close(fds[0].fd); close(fds[1].fd);
        execlp("qemu-system-x86_64", "qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-m", "256", "-nographic", "-no-reboot", "-kernel", argv[1], "-initrd", argv[2], "-append", "console=ttyS0 quiet", "-netdev", "user,id=net0", "-device", "virtio-net-pci,netdev=net0", (char *)NULL);
        perror("exec qemu"); _exit(127);
    }
    deadline = time(NULL) + 25;
    while (time(NULL) < deadline) {
        pid_t reaped = waitpid(child, &status, WNOHANG);
        if (reaped == child) { success = WIFEXITED(status) && WEXITSTATUS(status) == 0 && done == 3; child = -1; break; }
        if (reaped < 0) {
            if (errno == EINTR) continue;
            perror("waitpid"); child = -1; break;
        }
        int ready = poll(fds, 2, 200);
        if (ready < 0) { if (errno == EINTR) continue; perror("poll"); break; }
        if (fds[0].revents & POLLIN) {
            n = recvfrom(fds[0].fd, buf, sizeof buf, 0, (struct sockaddr *)&peer, &peer_len);
            if (dns_sent) {
                if (n != 2 || memcmp(buf, "OK", 2)) { fprintf(stderr, "invalid DNS confirmation\n"); break; }
                puts("HOST_DNS_OK"); fflush(stdout); done |= 1; fds[0].events = 0;
            } else {
                if (n != 30 || memcmp(buf + 12, question, sizeof question)) { fprintf(stderr, "invalid DNS query\n"); break; }
                buf[2] = 0x81; buf[3] = 0x80; buf[6] = 0; buf[7] = 1;
                memcpy(buf + n, answer, sizeof answer); n += sizeof answer;
                if (sendto(fds[0].fd, buf, n, 0, (struct sockaddr *)&peer, peer_len) != n) { perror("DNS send"); break; }
                dns_sent = 1;
            }
        }
        if (fds[1].revents & POLLIN) {
            int connection = accept(fds[1].fd, NULL, NULL);
            struct timeval timeout = { .tv_sec = 3 };
            if (connection < 0) { perror("accept"); break; }
            if (setsockopt(connection, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout) ||
                setsockopt(connection, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof timeout)) { perror("socket timeout"); close(connection); break; }
            if (receive_exact(connection, buf, sizeof request - 1) || memcmp(buf, request, sizeof request - 1) ||
                send(connection, response, sizeof response - 1, MSG_NOSIGNAL) != (ssize_t)(sizeof response - 1)) {
                fprintf(stderr, "invalid HTTP request or response failure\n"); close(connection); break;
            }
            if (receive_exact(connection, buf, 2) || memcmp(buf, "OK", 2)) { fprintf(stderr, "invalid HTTP confirmation\n"); close(connection); break; }
            close(connection); puts("HOST_HTTP_OK"); fflush(stdout); done |= 2; fds[1].events = 0;
        }
        if ((fds[0].revents | fds[1].revents) & (POLLERR | POLLHUP | POLLNVAL)) { fprintf(stderr, "listener failure\n"); break; }
    }
    if (child > 0) { fprintf(stderr, "probe failed or timed out\n"); kill(child, SIGKILL); while (waitpid(child, &status, 0) < 0 && errno == EINTR) {} }
    close(fds[0].fd); close(fds[1].fd);
    return success ? 0 : 1;
}
