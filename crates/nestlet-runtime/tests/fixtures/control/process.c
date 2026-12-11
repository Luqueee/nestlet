#include <arpa/inet.h>
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <unistd.h>

static void write_all(int fd, const void *data, size_t len)
{
    const char *p = data;
    while (len) {
        ssize_t n = write(fd, p, len);
        if (n < 0 && errno == EINTR)
            continue;
        if (n <= 0)
            _exit(111);
        p += n;
        len -= (size_t)n;
    }
}

int main(int argc, char **argv)
{
    if (argc != 2)
        return 2;
    if (!strcmp(argv[1], "network-server")) {
        int server = socket(AF_INET, SOCK_STREAM, 0);
        struct sockaddr_in address = { .sin_family = AF_INET, .sin_port = htons(8080) };
        if (server < 0 || bind(server, (struct sockaddr *)&address, sizeof address) ||
            listen(server, 4))
            return 3;
        write_all(STDOUT_FILENO, "ready\n", 6);
        for (;;) {
            int client = accept(server, NULL, NULL);
            if (client < 0) {
                if (errno == EINTR)
                    continue;
                return 4;
            }
            write_all(client, "guest-ok\n", 9);
            close(client);
        }
    }
    if (!strcmp(argv[1], "output")) {
        static const unsigned char out[] = { 'o', 'u', 't', 0, 0xff, 0xe2 };
        static const unsigned char rest[] = { 0x82, 0xac, '\n' };
        write_all(STDOUT_FILENO, out, sizeof out);
        write_all(STDERR_FILENO, "err\n", 4);
        write_all(STDOUT_FILENO, rest, sizeof rest);
        return 7;
    }
    if (!strcmp(argv[1], "context")) {
        char cwd[4096];
        const char *value = getenv("NESTLET_TEST_VALUE");
        if (!getcwd(cwd, sizeof cwd) || !value)
            return 3;
        printf("%s\n%s\n", cwd, value);
        return ferror(stdout) ? 4 : 0;
    }
    if (!strcmp(argv[1], "hold")) {
        write_all(STDOUT_FILENO, "ready\n", 6);
        write_all(STDERR_FILENO, "waiting\n", 8);
        for (;;)
            pause();
    }
    if (!strcmp(argv[1], "hold-identified")) {
        printf("%ld\n", (long)getpid());
        if (fflush(stdout))
            return 4;
        write_all(STDERR_FILENO, "waiting\n", 8);
        for (;;)
            pause();
    }
    if (!strcmp(argv[1], "hold-child")) {
        pid_t child = fork();
        if (child < 0)
            return 5;
        if (!child) {
            close(STDOUT_FILENO);
            close(STDERR_FILENO);
            for (;;)
                pause();
        }
        if (getpgid(child) != getpgrp())
            return 8;
        printf("%ld\n", (long)child);
        if (fflush(stdout))
            return 4;
        write_all(STDERR_FILENO, "waiting\n", 8);
        for (;;)
            pause();
    }
    if (!strcmp(argv[1], "check-child") || !strcmp(argv[1], "check-live")) {
        const char *value = getenv("NESTLET_TEST_CHILD_PID");
        char *end;
        long pid;
        if (!value)
            return 3;
        errno = 0;
        pid = strtol(value, &end, 10);
        if (errno || *end || pid <= 1 || (pid_t)pid != pid)
            return 3;
        if (!strcmp(argv[1], "check-live"))
            return kill((pid_t)pid, 0) == 0 ? 0 : 9;
        for (int i = 0; i < 500; i++) {
            if (kill((pid_t)pid, 0) < 0)
                return errno == ESRCH ? 0 : 4;
            usleep(10000);
        }
        return 9;
    }
    if (!strcmp(argv[1], "flood")) {
        char buf[8192];
        memset(buf, 'x', sizeof buf);
        for (;;)
            write_all(STDOUT_FILENO, buf, sizeof buf);
    }
    if (!strcmp(argv[1], "retained-pipe")) {
        pid_t child = fork();
        if (child < 0)
            return 5;
        if (!child) {
            sleep(3);
            _exit(0);
        }
        return 0;
    }
    if (!strcmp(argv[1], "signal")) {
        raise(SIGTERM);
        return 6;
    }
    return 2;
}
