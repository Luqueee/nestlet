#define main fixture_main
#define mount fake_mount
#define ioctl fake_ioctl
#define fopen fake_fopen
#define fclose fake_fclose
#define pause fake_pause
#include "init.c"
#undef main
#undef mount
#undef ioctl
#undef fopen
#undef fclose
#undef pause

#include <stdlib.h>

int fake_mount(const char *source, const char *target, const char *type,
               unsigned long flags, const void *data)
{
    (void)source; (void)target; (void)type; (void)flags; (void)data;
    return 0;
}

int fake_ioctl(int fd, unsigned long request, ...)
{
    (void)fd; (void)request;
    errno = EIO;
    return -1;
}

FILE *fake_fopen(const char *path, const char *mode)
{
    (void)mode;
    if (strcmp(path, "/dev/ttyS0") != 0)
        abort();
    return stdout;
}

int fake_fclose(FILE *stream)
{
    return fflush(stream);
}

int fake_pause(void)
{
    exit(0);
}

int main(void)
{
    return fixture_main();
}
