#define main fixture_main
#include "init.c"
#undef main
#include <stdlib.h>
#include <sys/reboot.h>
#include <sys/time.h>
static void fail(const char *s) { perror(s); fflush(NULL); reboot(RB_POWER_OFF); for (;;) pause(); }
static int conn(int type, int port) {
 int s=socket(AF_INET,type,0); struct timeval t={.tv_sec=3}; struct sockaddr_in a={.sin_family=AF_INET,.sin_port=htons(port)};
 if(s<0 || setsockopt(s,SOL_SOCKET,SO_RCVTIMEO,&t,sizeof t)<0 || setsockopt(s,SOL_SOCKET,SO_SNDTIMEO,&t,sizeof t)<0) fail("socket");
 inet_pton(AF_INET,"10.0.2.2",&a.sin_addr); if(connect(s,(void *)&a,sizeof a)<0) fail("connect"); return s;
}
int main(void) {
 char b[512]; int s; ssize_t n;
 static const unsigned char query[]={0x12,0x34,1,0,0,1,0,0,0,0,0,0,4,'t','e','s','t',7,'i','n','v','a','l','i','d',0,0,1,0,1};
 if(mount("devtmpfs","/dev","devtmpfs",0,NULL)||mount("sysfs","/sys","sysfs",0,NULL)||configure_network()) fail("setup");
 s=conn(SOCK_DGRAM,38445); if(send(s,query,sizeof query,0)!=(ssize_t)sizeof query) fail("dns send"); n=recv(s,b,sizeof b,0); if(n!=46 || memcmp(b,"\x12\x34\x81\x80",4) || memcmp(b+42,"\x0a\x00\x02\x02",4)) fail("dns response"); if(send(s,"OK",2,0)!=2) fail("dns confirmation"); close(s); puts("DNS_PROBE_OK test.invalid=10.0.2.2");
 s=conn(SOCK_STREAM,38446); if(send(s,"GET / HTTP/1.0\r\n\r\n",18,0)!=18) fail("http send"); {
  static const char response[] = "HTTP/1.0 200 OK\r\nContent-Length: 10\r\n\r\nfixture-ok";
  size_t received = 0;
  while (received < sizeof response - 1) {
   n = recv(s, b + received, sizeof response - 1 - received, 0);
   if (n < 0 && errno == EINTR) continue;
   if (n <= 0) fail("http response");
   received += (size_t)n;
  }
  if (memcmp(b, response, sizeof response - 1)) fail("http response");
 }
 if (send(s,"OK",2,0)!=2)
  fail("http confirmation");
 close(s); puts("HTTP_PROBE_OK fixture-ok"); fflush(NULL); reboot(RB_POWER_OFF); for (;;) pause();
}
