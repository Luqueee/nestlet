#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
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

int main(int argc, char **argv) {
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
