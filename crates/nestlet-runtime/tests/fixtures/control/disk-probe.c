#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <unistd.h>

int main(int argc, char **argv)
{
    char marker[32] = {0};
    FILE *file;
    int result = 1;
    if (argc != 2 || (strcmp(argv[1], "write") && strcmp(argv[1], "read")))
        return 2;
    if (mkdir("/disk-probe-mount", 0700) && errno != EEXIST) {
        perror("mkdir");
        return 1;
    }
    if (mount("/dev/vdb", "/disk-probe-mount", "ext4", 0, NULL)) {
        perror("mount /dev/vdb");
        return 1;
    }
    file = fopen("/disk-probe-mount/marker", "r");
    if (!file || !fgets(marker, sizeof marker, file)) {
        perror("read marker");
        if (file) fclose(file);
        goto done;
    }
    if (fclose(file) || strcmp(marker, "workspace-base\n"))
        goto done;
    if (!strcmp(argv[1], "write")) {
        file = fopen("/disk-probe-mount/private", "w");
        if (!file || fputs("instance-write\n", file) == EOF) {
            perror("write marker");
            if (file) fclose(file);
            goto done;
        }
        if (fclose(file)) goto done;
    } else if (access("/disk-probe-mount/private", F_OK) == 0 || errno != ENOENT) {
        fputs("private write unexpectedly visible\n", stderr);
        goto done;
    }
    result = 0;
done:
    if (umount("/disk-probe-mount")) {
        perror("umount");
        result = 1;
    }
    return result;
}
