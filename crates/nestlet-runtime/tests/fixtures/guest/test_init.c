#define main guest_init_main
#include "init.c"
#undef main
#include <assert.h>

int main(void)
{
    static const char expected[] = "NESTLET_READY_V1\n";
    char received[sizeof(expected) + 1];
    int fds[2];
    ssize_t n;

    assert(pipe(fds) == 0);
    assert(send_ready(fds[1]) == 0);
    assert(close(fds[1]) == 0);
    n = read(fds[0], received, sizeof(received));
    assert(n == (ssize_t)(sizeof(expected) - 1));
    assert(memcmp(received, expected, sizeof(expected) - 1) == 0);
    assert(read(fds[0], received, sizeof(received)) == 0);
    assert(close(fds[0]) == 0);
    assert(send_ready(-1) == -1);
    return 0;
}
