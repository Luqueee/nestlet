#include <arpa/inet.h>
#include <errno.h>
#include <net/if.h>
#include <net/route.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

static void report_network_failure(FILE *serial)
{
    fputs("NESTLET_NETWORK_SETUP_FAILED!", serial);
}

static int configure_network(void)
{
    struct ifreq iface = {0};
    struct sockaddr_in *address = (struct sockaddr_in *)&iface.ifr_addr;
    struct rtentry route = {0};
    FILE *resolver;
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    int result = -1;

    if (fd < 0)
        return -1;
    strcpy(iface.ifr_name, "eth0");
    if (ioctl(fd, SIOCGIFFLAGS, &iface) < 0) {
        if (errno == ENODEV)
            result = 0;
        goto out;
    }
    iface.ifr_flags |= IFF_UP;
    if (ioctl(fd, SIOCSIFFLAGS, &iface) < 0)
        goto out;
    address->sin_family = AF_INET;
    inet_pton(AF_INET, "10.0.2.15", &address->sin_addr);
    if (ioctl(fd, SIOCSIFADDR, &iface) < 0)
        goto out;
    inet_pton(AF_INET, "255.255.255.0", &address->sin_addr);
    if (ioctl(fd, SIOCSIFNETMASK, &iface) < 0)
        goto out;
    ((struct sockaddr_in *)&route.rt_dst)->sin_family = AF_INET;
    ((struct sockaddr_in *)&route.rt_genmask)->sin_family = AF_INET;
    ((struct sockaddr_in *)&route.rt_gateway)->sin_family = AF_INET;
    inet_pton(AF_INET, "10.0.2.2", &((struct sockaddr_in *)&route.rt_gateway)->sin_addr);
    route.rt_flags = RTF_UP | RTF_GATEWAY;
    route.rt_dev = "eth0";
    if (ioctl(fd, SIOCADDRT, &route) < 0)
        goto out;
    resolver = fopen("/etc/resolv.conf", "w");
    if (!resolver)
        goto out;
    if (fputs("nameserver 10.0.2.3\noptions timeout:1 attempts:1\n", resolver) < 0) {
        fclose(resolver);
        goto out;
    }
    if (fclose(resolver) < 0)
        goto out;
    result = 0;
out:
    close(fd);
    return result;
}

int main(void)
{
    pid_t child;
    int status;

    if (mount("devtmpfs", "/dev", "devtmpfs", 0, NULL) ||
        mount("sysfs", "/sys", "sysfs", 0, NULL)) {
        perror("fixture init: mount");
        goto failed;
    }
    if (configure_network() < 0) {
        FILE *serial = fopen("/dev/ttyS0", "w");
        if (serial) {
            report_network_failure(serial);
            fclose(serial);
        }
        goto failed;
    }
    child = fork();
    if (child < 0) {
        perror("fixture init: fork");
        goto failed;
    }
    if (child == 0) {
        execl("/agent", "/agent", (char *)NULL);
        perror("fixture init: exec agent");
        _exit(127);
    }
    for (;;) {
        pid_t reaped = waitpid(-1, &status, 0);
        if (reaped == child)
            break;
        if (reaped > 0 || (reaped < 0 && errno == EINTR))
            continue;
        perror("fixture init: wait agent");
        goto failed;
    }
    if (WIFEXITED(status))
        fprintf(stderr, "fixture init: agent exited with status %d\n", WEXITSTATUS(status));
    else if (WIFSIGNALED(status))
        fprintf(stderr, "fixture init: agent terminated by signal %d\n", WTERMSIG(status));
    else
        fprintf(stderr, "fixture init: agent stopped unexpectedly\n");
failed:
    /* PID 1 remains available for the owning host to stop the guest. */
    for (;;)
        pause();
}
