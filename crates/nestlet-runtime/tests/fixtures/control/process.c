#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <dirent.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/sysmacros.h>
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
    if (!strcmp(argv[1], "share-probe")) {
        char buf[5];
        int input = open("/external/nested/marker", O_RDONLY);
        if (input < 0 || read(input, buf, sizeof buf) != sizeof buf ||
            memcmp(buf, "hello", sizeof buf) || close(input))
            return 3;
        int output = open("/internal/result", O_WRONLY | O_CREAT | O_EXCL, 0600);
        if (output < 0 || write(output, "ok", 2) != 2 || close(output))
            return 4;
        return 0;
    }
    if (!strcmp(argv[1], "output")) {
        static const unsigned char out[] = { 'o', 'u', 't', 0, 0xff, 0xe2 };
        static const unsigned char rest[] = { 0x82, 0xac, '\n' };
        write_all(STDOUT_FILENO, out, sizeof out);
        write_all(STDERR_FILENO, "err\n", 4);
        write_all(STDOUT_FILENO, rest, sizeof rest);
        return 7;
    }
    if (!strcmp(argv[1], "workspace-proxy")) {
        const char *names[] = {"HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy", "OTHER"};
        for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); ++i) {
            const char *value = getenv(names[i]);
            printf("%s=%s\n", names[i], value ? value : "<unset>");
        }
        return ferror(stdout) ? 4 : 0;
    }
    if (!strcmp(argv[1], "workspace-groups")) {
        gid_t groups[64];
        int n = getgroups(64, groups);
        if (n < 0) return 4;
        printf("%u:%u", (unsigned)getuid(), (unsigned)getgid());
        for (int i = 0; i < n; ++i) printf(":%u", (unsigned)groups[i]);
        putchar('\n');
        return 0;
    }
    if (!strcmp(argv[1], "assert-no-sentinel"))
        return access("/oci-entrypoint-ran", F_OK) == -1 && errno == ENOENT ? 0 : 1;
    if (!strcmp(argv[1], "workspace-ids")) {
        printf("%u:%u:%u:%u\n", (unsigned)getuid(), (unsigned)geteuid(),
               (unsigned)getgid(), (unsigned)getegid());
        return ferror(stdout) ? 4 : 0;
    }
    if (!strcmp(argv[1], "workspace-mount")) {
        struct statvfs info;
        if (statvfs("/", &info))
            return 3;
        printf("nosuid=%d nodev=%d\n", !!(info.f_flag & ST_NOSUID),
               !!(info.f_flag & ST_NODEV));
        return ferror(stdout) ? 4 : 0;
    }
    if (!strcmp(argv[1], "workspace-linux")) {
        const char *names[] = {"null", "zero", "random", "urandom"};
        const unsigned minors[] = {3, 5, 8, 9};
        DIR *dir = opendir("/dev");
        struct dirent *entry;
        unsigned seen = 0;
        if (!dir) return 3;
        while ((entry = readdir(dir))) {
            if (!strcmp(entry->d_name, ".") || !strcmp(entry->d_name, ".."))
                continue;
            size_t i;
            for (i = 0; i < 4 && strcmp(entry->d_name, names[i]); i++) {}
            if (i == 4 || (seen & (1U << i))) return 4;
            char path[32];
            struct stat st;
            snprintf(path, sizeof path, "/dev/%s", names[i]);
            if (stat(path, &st) || !S_ISCHR(st.st_mode) ||
                major(st.st_rdev) != 1 || minor(st.st_rdev) != minors[i])
                return 5;
            int fd = open(path, i == 0 ? O_WRONLY : O_RDONLY);
            char byte = 1;
            if (fd < 0 || (i == 0 ? write(fd, &byte, 1) != 1 : read(fd, &byte, 1) != 1) ||
                (i == 1 && byte != 0) || close(fd))
                return 6;
            seen |= 1U << i;
        }
        if (closedir(dir) || seen != 15) return 7;
        struct statvfs info;
        if (statvfs("/proc", &info) ||
            (info.f_flag & (ST_RDONLY | ST_NOSUID | ST_NODEV | ST_NOEXEC)) !=
                (ST_RDONLY | ST_NOSUID | ST_NODEV | ST_NOEXEC))
            return 8;
        int status = open("/proc/self/status", O_RDONLY);
        char buf[8192];
        if (status < 0 || read(status, buf, sizeof buf) <= 0 || close(status))
            return 9;
        if (access("/proc/sys", F_OK) == 0 || errno != ENOENT)
            return 10;
        FILE *mounts = fopen("/proc/self/mountinfo", "r");
        int restricted = 0;
        if (!mounts) return 11;
        while (fgets(buf, sizeof buf, mounts))
            if (strstr(buf, " /proc ") && strstr(buf, " - proc ") &&
                (strstr(buf, "hidepid=2") || strstr(buf, "hidepid=invisible")) &&
                strstr(buf, "subset=pid"))
                restricted = 1;
        if (ferror(mounts) || fclose(mounts) || !restricted) return 12;
        int server = socket(AF_INET, SOCK_STREAM, 0);
        int client = socket(AF_INET, SOCK_STREAM, 0);
        struct sockaddr_in address = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
        socklen_t len = sizeof address;
        if (server < 0 || client < 0 || bind(server, (struct sockaddr *)&address, len) ||
            getsockname(server, (struct sockaddr *)&address, &len) || listen(server, 1) ||
            connect(client, (struct sockaddr *)&address, len))
            return 13;
        int accepted = accept(server, NULL, NULL);
        char byte;
        if (accepted < 0 || write(client, "x", 1) != 1 ||
            read(accepted, &byte, 1) != 1 || byte != 'x')
            return 14;
        close(accepted);
        close(client);
        close(server);
        return 0;
    }
    if (!strcmp(argv[1], "mountpoint-prepare") || !strcmp(argv[1], "mountpoint-check")) {
        const char *which = getenv("NESTLET_TEST_MOUNTPOINT");
        const char *kind = getenv("NESTLET_TEST_KIND");
        char path[128];
        struct stat st;
        if (!which || !kind || (strcmp(which, "dev") && strcmp(which, "proc")) ||
            (strcmp(kind, "file") && strcmp(kind, "symlink")))
            return 3;
        snprintf(path, sizeof path, "/run/nestlet-workspace/rootfs/%s", which);
        if (!strcmp(argv[1], "mountpoint-prepare")) {
            if (rmdir(path)) return 4;
            if (!strcmp(kind, "symlink"))
                return symlink("work", path) ? 5 : 0;
            int fd = open(path, O_CREAT | O_EXCL | O_WRONLY, 0600);
            return fd < 0 || close(fd) ? 6 : 0;
        }
        if (lstat(path, &st) ||
            (!strcmp(kind, "symlink") ? !S_ISLNK(st.st_mode) : !S_ISREG(st.st_mode)) ||
            access("/run/nestlet-workspace/rootfs/workload-ran", F_OK) == 0 ||
            errno != ENOENT)
            return 7;
        if (unlink(path) || mkdir(path, 0755)) return 8;
        return 0;
    }
    if (!strcmp(argv[1], "mark-workload")) {
        int fd = open("/workload-ran", O_CREAT | O_EXCL | O_WRONLY, 0600);
        return fd < 0 || close(fd) ? 3 : 0;
    }
    if (!strcmp(argv[1], "workspace-context")) {
        char cwd[4096];
        const char *value = getenv("NESTLET_TEST_VALUE");
        if (!getcwd(cwd, sizeof cwd) || !value)
            return 3;
        printf("%s\n%s\n%u:%u\n", cwd, value, (unsigned)getuid(), (unsigned)getgid());
        return ferror(stdout) ? 4 : 0;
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
