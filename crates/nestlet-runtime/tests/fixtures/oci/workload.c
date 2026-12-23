#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <net/if.h>
#include <net/if_arp.h>
#include <netinet/if_ether.h>
#include <netinet/in.h>
#include <netinet/ip.h>
#include <netinet/tcp.h>
#include <netinet/udp.h>
#include <netpacket/packet.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/ioctl.h>
#include <sys/time.h>
#include <unistd.h>

static const char *env_or_empty(const char *name) {
    const char *value = getenv(name);
    return value ? value : "";
}

static void serve_http(int client) {
    char request[1024] = {0};
    size_t used = 0;
    while (used < sizeof(request) - 1) {
        ssize_t n = read(client, request + used, sizeof(request) - 1 - used);
        if (n <= 0) return;
        used += (size_t)n;
        if (strstr(request, "\r\n\r\n")) {
            const char *body = env_or_empty("EXTRA");
            dprintf(client, "HTTP/1.1 200 OK\r\nContent-Length: %zu\r\nConnection: close\r\n\r\n%s\n",
                    strlen(body) + 1, body);
            return;
        }
    }
}

static volatile sig_atomic_t interrupted;

static void interrupt_workload(int signal) {
    (void)signal;
    interrupted = 1;
}

static int terminal_probe(void) {
    struct sigaction action = { .sa_handler = interrupt_workload };
    if (!isatty(0) || !isatty(1) || !isatty(2) || sigaction(SIGINT, &action, NULL))
        return 1;
    setvbuf(stdout, NULL, _IOLBF, 0);
    puts("pty-ready");
    for (;;) {
        char line[64];
        if (!fgets(line, sizeof(line), stdin)) {
            if (!interrupted) return ferror(stdin) ? 1 : 0;
            interrupted = 0;
            clearerr(stdin);
            puts("pty-interrupted");
            continue;
        }
        if (!strcmp(line, "exit\n")) return 23;
        if (!strcmp(line, "size\n")) {
            struct winsize size;
            if (ioctl(0, TIOCGWINSZ, &size)) return 1;
            printf("pty-size %u %u\n", (unsigned)size.ws_row, (unsigned)size.ws_col);
        }
    }
}

static int flood(void) {
    static char output[32768];
    memset(output, 'x', sizeof(output));
    while (write(STDOUT_FILENO, output, sizeof(output)) > 0) {}
    return 1;
}

static uint32_t add(uint32_t sum, const void *data, size_t size) {
    const unsigned char *bytes = data;
    for (size_t i = 0; i < size; i++) sum += i % 2 ? bytes[i] : (uint32_t)bytes[i] << 8;
    return sum;
}

static uint16_t checksum(uint32_t sum) {
    while (sum >> 16) sum = (sum & 0xffff) + (sum >> 16);
    return htons((uint16_t)~sum);
}

/* Hands the gateway a TCP SYN or a UDP datagram for each port of `address`, also for
   addresses the kernel would never send there, and prints the TCP ports that answer. */
static int forge(const char *address, int protocol, int first, int last) {
    static char open[65536];
    struct sockaddr_in gateway = { .sin_family = AF_INET, .sin_port = htons(9) };
    struct ifreq own = { .ifr_name = "eth0" };
    struct arpreq neighbor = { .arp_dev = "eth0" };
    struct sockaddr_ll link = { .sll_family = AF_PACKET, .sll_protocol = htons(ETH_P_IP),
                                .sll_ifindex = (int)if_nametoindex("eth0"), .sll_halen = ETH_ALEN };
    struct timeval patience = { .tv_sec = 2 };
    struct { struct iphdr ip; union { struct tcphdr tcp; struct { struct udphdr header; char data[4]; } udp; }; } packet;
    struct in_addr source, target;
    size_t size = protocol == IPPROTO_TCP ? sizeof(packet.tcp) : sizeof(packet.udp);
    int udp = socket(AF_INET, SOCK_DGRAM, 0);
    int raw = socket(AF_PACKET, SOCK_DGRAM, htons(ETH_P_IP));
    if (udp < 0 || raw < 0 || ioctl(udp, SIOCGIFADDR, &own) ||
        setsockopt(raw, SOL_SOCKET, SO_RCVTIMEO, &patience, sizeof(patience)) ||
        inet_pton(AF_INET, "10.0.2.2", &gateway.sin_addr) != 1 ||
        inet_pton(AF_INET, address, &target) != 1)
        return 1;
    source = ((struct sockaddr_in *)&own.ifr_addr)->sin_addr;
    /* An ordinary datagram makes the kernel ask for the link address of the gateway. */
    memcpy(&neighbor.arp_pa, &gateway, sizeof(gateway));
    for (int tries = 0; ioctl(udp, SIOCGARP, &neighbor) || !(neighbor.arp_flags & ATF_COM); tries++) {
        if (tries == 100) return 2;
        sendto(udp, "", 1, 0, (struct sockaddr *)&gateway, sizeof(gateway));
        usleep(20000);
    }
    memcpy(link.sll_addr, neighbor.arp_ha.sa_data, ETH_ALEN);
    for (int port = first; port <= last; port++) {
        memset(&packet, 0, sizeof(packet));
        packet.ip = (struct iphdr){ .version = 4, .ihl = 5, .ttl = 64, .protocol = (uint8_t)protocol,
                                    .tot_len = htons((uint16_t)(sizeof(packet.ip) + size)),
                                    .saddr = source.s_addr, .daddr = target.s_addr };
        packet.ip.check = checksum(add(0, &packet.ip, sizeof(packet.ip)));
        uint32_t pseudo = add((uint32_t)protocol + (uint32_t)size, &packet.ip.saddr, 8);
        if (protocol == IPPROTO_TCP) {
            packet.tcp = (struct tcphdr){ .source = htons(40000), .dest = htons((uint16_t)port),
                                          .seq = htonl(1), .doff = 5, .syn = 1, .window = htons(65535) };
            packet.tcp.check = checksum(add(pseudo, &packet.tcp, size));
        } else {
            packet.udp.header = (struct udphdr){ .source = htons(40000), .dest = htons((uint16_t)port),
                                                 .len = htons((uint16_t)size) };
            packet.udp.header.check = checksum(add(pseudo, &packet.udp, size));
        }
        while (sendto(raw, &packet, sizeof(packet.ip) + size, 0, (struct sockaddr *)&link, sizeof(link)) < 0) {
            if (errno != ENOBUFS) return 3;
            usleep(1000);
        }
    }
    ssize_t got;
    while ((got = recv(raw, &packet, sizeof(packet), 0)) >= 0)
        if (got == sizeof(packet) && packet.ip.protocol == IPPROTO_TCP && packet.ip.saddr == target.s_addr &&
            packet.tcp.syn && packet.tcp.ack)
            open[ntohs(packet.tcp.source)] = 1;
    for (int port = first; port <= last; port++)
        if (open[port]) printf("open %d\n", port);
    return ferror(stdout) ? 1 : 0;
}

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "pty-probe")) return terminal_probe();
    if (argc == 2 && !strcmp(argv[1], "flood")) return flood();
    if (argc == 6 && !strcmp(argv[1], "forge"))
        return forge(argv[2], strcmp(argv[3], "udp") ? IPPROTO_TCP : IPPROTO_UDP, atoi(argv[4]), atoi(argv[5]));
    if (argc == 2 && !strcmp(argv[1], "default-args")) {
        puts("oci-default-argv");
        return 17;
    }
    if (argc == 2 && !strcmp(argv[1], "stdio-probe")) {
        int byte = getchar();
        int end = getchar();
        if (byte == EOF || end != EOF) return 1;
        printf("stdout:%c\n", byte);
        fputs("stderr\n", stderr);
        return 24;
    }
    if (argc == 2 && strcmp(argv[1], "write-private") == 0) {
        FILE *file = fopen("/private-marker", "w");
        if (!file) return 1;
        if (fputs("private\n", file) == EOF || fclose(file) != 0) return 1;
        return 0;
    }
    if (argc == 2 && strcmp(argv[1], "check-original") == 0) {
        FILE *file = fopen("/private-marker", "r");
        if (file) {
            fclose(file);
            return 1;
        }
        if (errno != ENOENT) return 1;
        file = fopen("/preserved.txt", "r");
        if (!file) return 1;
        char line[64];
        int ok = fgets(line, sizeof(line), file) &&
                 strcmp(line, "preserved lower file\n") == 0;
        return fclose(file) == 0 && ok ? 0 : 1;
    }
    if (argc == 2 && strcmp(argv[1], "check-no-entrypoint") == 0) {
        FILE *file = fopen("/oci-entrypoint-ran", "r");
        if (file) {
            fclose(file);
            return 1;
        }
        return errno == ENOENT ? 0 : 1;
    }
    if (argc == 2 && strcmp(argv[1], "sentinel") == 0) {
        FILE *file = fopen("/oci-entrypoint-ran", "w");
        if (!file) return 1;
        if (fputs("ENTRYPOINT CMD ran\n", file) == EOF || fclose(file) != 0) return 1;
        return 0;
    }
    if (argc == 2 && strcmp(argv[1], "context") == 0) {
        char cwd[256];
        if (!getcwd(cwd, sizeof(cwd))) return 1;
        printf("cwd=%s uid=%d gid=%d FIXTURE=%s EXTRA=%s\n", cwd, (int)getuid(),
               (int)getgid(), env_or_empty("FIXTURE"), env_or_empty("EXTRA"));
        return ferror(stdout) ? 1 : 0;
    }
    int http = argc == 2 && strcmp(argv[1], "serve-http") == 0;
    if (http || (argc == 2 && strcmp(argv[1], "serve") == 0)) {
        int server = socket(AF_INET, SOCK_STREAM, 0);
        struct sockaddr_in address = { .sin_family = AF_INET, .sin_port = htons(8080) };
        if (server < 0 || bind(server, (struct sockaddr *)&address, sizeof(address)) ||
            listen(server, 4))
            return 1;
        puts("ready");
        fflush(stdout);
        for (;;) {
            int client = accept(server, NULL, NULL);
            if (client < 0) {
                if (errno == EINTR) continue;
                return 1;
            }
            if (http)
                serve_http(client);
            else
                dprintf(client, "guest-ok FIXTURE=%s\n", env_or_empty("FIXTURE"));
            close(client);
        }
    }
    if (argc == 3 && strcmp(argv[1], "fetch") == 0) {
        struct sockaddr_in address = { .sin_family = AF_INET, .sin_port = htons((unsigned short)atoi(argv[2])) };
        char buffer[64];
        ssize_t length;
        int client = socket(AF_INET, SOCK_STREAM, 0);
        if (client < 0 || inet_pton(AF_INET, "10.0.2.2", &address.sin_addr) != 1 ||
            connect(client, (struct sockaddr *)&address, sizeof(address)))
            return 1;
        while ((length = read(client, buffer, sizeof(buffer))) > 0)
            if (fwrite(buffer, 1, (size_t)length, stdout) != (size_t)length) return 1;
        return length < 0 || ferror(stdout) ? 1 : 0;
    }
    printf("oci fixture workload");
    for (int i = 1; i < argc; i++) printf(" %s", argv[i]);
    putchar('\n');
    return ferror(stdout) ? 1 : 0;
}
