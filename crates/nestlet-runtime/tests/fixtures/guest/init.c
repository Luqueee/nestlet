#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <unistd.h>

static int control_port(char *device, size_t size)
{
    DIR *ports = opendir("/sys/class/virtio-ports");
    struct dirent *entry;
    int found = 0;

    if (!ports)
        return 0;
    while ((entry = readdir(ports))) {
        char path[512], name[128];
        FILE *file;

        if (strncmp(entry->d_name, "vport", 5) != 0 ||
            snprintf(path, sizeof(path), "/sys/class/virtio-ports/%s/name", entry->d_name) >= (int)sizeof(path))
            continue;
        file = fopen(path, "r");
        if (!file)
            continue;
        if (fgets(name, sizeof(name), file) && strcmp(name, "nestlet.control\n") == 0 &&
            snprintf(device, size, "/dev/%s", entry->d_name) < (int)size)
            found = 1;
        fclose(file);
        if (found)
            break;
    }
    closedir(ports);
    return found;
}

static int send_ready(int fd)
{
    static const char message[] = "NESTLET_READY_V1\n";
    size_t sent = 0;

    while (sent < sizeof(message) - 1) {
        ssize_t n = write(fd, message + sent, sizeof(message) - 1 - sent);
        if (n < 0 && errno == EINTR)
            continue;
        if (n <= 0)
            return -1;
        sent += (size_t)n;
    }
    return 0;
}

int main(void)
{
    char device[512];
    int fd;

    if (mount("devtmpfs", "/dev", "devtmpfs", 0, NULL) ||
        mount("sysfs", "/sys", "sysfs", 0, NULL)) {
        perror("mount");
        return 1;
    }
    while (!control_port(device, sizeof(device)) || access(device, F_OK) != 0)
        usleep(100000);
    if (mkdir("/dev/virtio-ports", 0755) && errno != EEXIST) {
        perror("mkdir");
        return 1;
    }
    if (symlink(device, "/dev/virtio-ports/nestlet.control")) {
        perror("symlink");
        return 1;
    }
    fd = open("/dev/virtio-ports/nestlet.control", O_WRONLY);
    if (fd < 0) {
        perror("open control port");
        return 1;
    }
    if (send_ready(fd)) {
        perror("write control port");
        return 1;
    }
    for (;;)
        pause();
}
