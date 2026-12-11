# Guest workload exec observation experiments

These independent, bounded Linux experiments investigate whether a guest supervisor can distinguish an actual workload exec from helper startup, a known preparation error or an uncertain outcome. They used an owned QEMU VM and the fixture kernel, but experimental initramfs files, not the Nestlet agent or its protocol. They did not change the repository, install software, use sudo, access external infrastructure or touch unrelated processes during the experiments. The scratch paths below are historical local inputs and outputs, not durable dependencies; each experiment includes its exact source and recipe. Preserve uncertainty when evidence is incomplete. No mechanism, security boundary or implementation is approved by these results.

The observations are cumulative: ptrace detects exec but changes setuid semantics; EOF plus a nonblocking wait can produce a false positive; proc connector observed exec without that particular setuid change but its lossy delivery, correlation and environment constraints remain unresolved. Neither workload readiness nor protocol-level acknowledgment is established. The excerpts retain the Spanish wording of the original investigation.

## Follow-up: simulated loss with protocol v2

On Linux x86-64, a separate owned QEMU/KVM guest ran an instrumented temporary
copy of the agent through protocol v2. After receiving and correlating the
workload's exec event, that copy discarded it and waited 500 ms for the
workload to record its PID. Start returned `workload exec uncertain: Ok(false)`;
an independent guest process found the workload PID absent (`ESRCH`). The event
PID matched the workload, not the agent or checker. The workspace directory was
removed on cleanup.

The temporary source and test were removed, so this experiment is not
reproducible from the current files. Loss was simulated after event reception:
this is not evidence of real netlink loss or behavior on other kernels. The
production agent was not modified.

---

# Ptrace en guest QEMU aislado

Kernel del fixture de control/readiness Linux 6.12.63, SHA-256 `08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba`, origen y construcción en `crates/nestlet-runtime/tests/fixtures/control/README.md` y `guest/README.md`. Se usó ese kernel, no su initramfs ni el agente: initramfs experimental propio, sin disco ni red. QEMU 11.1.4 KVM, GCC 16.2.1 estático, cpio 2.15, gzip 1.15; sin sudo, sin tocar procesos ajenos. Código, ejecutable, initramfs y log retenidos en `/tmp/nestlet-ptrace-guest.Lk6YjOhu/`. Código SHA-256 `dbbd8829dcd732ccacab5b11ba8e2d83da1543cf1c4c1baae66b39b884c0f585`, ejecutable `81cefda7b3f759be650ce4cf57863c38a133f73475af97a00377450dd3e8dde4`, initramfs `982393ba95fb693f6fbfeb49164c2f2875f16300e284dd7adadf893effb1d02a`. Hashes identifican esta ejecución, no garantizan builds idénticos.

Reproducción desde directorio temporal propio, poniendo el código de abajo en `$D/probe.c`, y verificando kernel existente:

```sh
D=$(mktemp -d /tmp/nestlet-ptrace-guest.XXXXXXXX)
K=/tmp/nestlet-reviewfix.VwUaZlie/a/bzImage
printf '%s  %s\n' 08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba "$K" | sha256sum -c -
cc -static -O2 -Wall -o "$D/init" "$D/probe.c"
mkdir "$D/root"; cp "$D/init" "$D/root/init"
(cd "$D/root" && printf './init\0' | cpio --null -o -H newc --owner=0:0 2>/dev/null | gzip -n > "$D/initramfs.gz")
timeout -k 3s 45s qemu-system-x86_64 -enable-kvm -cpu host -m 256 -smp 1 -nodefaults -no-reboot -display none -serial stdio -monitor none -nic none -kernel "$K" -initrd "$D/initramfs.gz" -append 'console=ttyS0 panic=1' > "$D/guest.log" 2>&1
# QEMU exit 0 no basta: comprobar también FINAL failures=0 y cada línea WORK/RESULT.
```

Resultado: QEMU 0 y `FINAL failures=0`. El guest registró `LSM: initializing lsm=capability,selinux`; ptrace fue permitido, pero no se midió el estado enforcing ni se probaron políticas SELinux distintas. `/proc/self/status` mostró Seccomp 0 y NoNewPrivs 0; no implica compatibilidad con seccomp/LSM arbitrarios. El supervisor PID 1 root tiene capacidades efectivas completas; el hijo limpia grupos y cambia a uid 1234/gid 2345 antes de TRACEME. No prueba tracer sin privilegios ni cambio de credenciales tras activar el trazado.

```text
SUID mode=4755 uid=0
STATUS Uid:	0	0	0	0
STATUS Gid:	0	0	0	0
STATUS CapPrm:	000001ffffffffff
STATUS CapEff:	000001ffffffffff
STATUS NoNewPrivs:	0
STATUS Seccomp:	0
OBS normal stop=5 event=4
WORK scenario=normal argv0=chosen-argv0 env=guest-value cwd=/work uid=1234 euid=1234 gid=2345 egid=2345
STATUS Uid:	1234	1234	1234	1234
STATUS Gid:	2345	2345	2345	2345
STATUS CapPrm:	0000000000000000
STATUS CapEff:	0000000000000000
STATUS NoNewPrivs:	0
STATUS Seccomp:	0
RESULT normal exec=1 errno_bytes=0 errno=0 exit=42 signal=0 term_stops=0
RESULT failed-exec exec=0 errno_bytes=4 errno=2 exit=102 signal=0 term_stops=0
RESULT pre-death exec=0 errno_bytes=0 errno=0 exit=-1 signal=9 term_stops=0
OBS signal stop=5 event=4
OBS signal stop=15 event=0
RESULT signal exec=1 errno_bytes=0 errno=0 exit=-1 signal=15 term_stops=1
WORK scenario=suid-untraced argv0=chosen-argv0 env=guest-value cwd=/work uid=1234 euid=0 gid=2345 egid=2345
STATUS Uid:	1234	0	0	0
STATUS Gid:	2345	2345	2345	2345
STATUS CapPrm:	000001ffffffffff
STATUS CapEff:	000001ffffffffff
STATUS NoNewPrivs:	0
STATUS Seccomp:	0
RESULT suid-untraced exec=0 errno_bytes=0 errno=0 exit=42 signal=0 term_stops=0
OBS suid-traced stop=5 event=4
WORK scenario=suid-traced argv0=chosen-argv0 env=guest-value cwd=/work uid=1234 euid=1234 gid=2345 egid=2345
STATUS Uid:	1234	1234	1234	1234
STATUS Gid:	2345	2345	2345	2345
STATUS CapPrm:	0000000000000000
STATUS CapEff:	0000000000000000
STATUS NoNewPrivs:	0
STATUS Seccomp:	0
RESULT suid-traced exec=1 errno_bytes=0 errno=0 exit=42 signal=0 term_stops=0
FINAL failures=0
```

Conclusiones: evento 4/SIGTRAP ocurre antes de continuar exec; argv0, env, cwd y uid/gid se observaron en workload que salió 42 inmediatamente. Fallo ENOENT dejó errno completo y ningún evento; SIGKILL previo dejó EOF y ningún evento. Inyectar SIGTERM al tracee parado por exec produjo parada de entrega 15, luego su reinyección por PTRACE_CONT produjo terminación 15 sin ejecutar el cuerpo observado. No se comprobó SIGSTOP de grupo ni descendientes. El caso setuid copió el mismo ELF estático a `/suid`, propiedad root y modo 4755 dentro del guest: sin tracer euid 0 y capacidades elevadas; con tracer euid 1234 y capacidades cero. Es una incompatibilidad real en este guest, no una prueba separada de file capabilities. Para workloads que dependan de setuid, ptrace cambia semántica y no es una solución transparente universal. Evento exec no demuestra entrada en main ni readiness; el mecanismo puede proseguir solo como opción compatible explícita y con incertidumbre para casos no confirmables. Pérdida de tracer, pérdida de ack, chroot, scripts/cargador dinámico, proceso multihilo, lifecycle y protocolo real no se probaron. Sin afirmaciones de seguridad.

## Código exacto

```c
#define _GNU_SOURCE
#include <sys/ptrace.h>
#include <sys/wait.h>
#include <sys/mount.h>
#include <sys/reboot.h>
#include <sys/stat.h>
#include <unistd.h>
#include <fcntl.h>
#include <signal.h>
#include <grp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
static void die(const char*s){perror(s);_exit(100);}
static void dump(const char *p){char b[512]; FILE*f=fopen(p,"r");if(!f){printf("%s unavailable errno=%d\n",p,errno);return;}while(fgets(b,sizeof b,f))if(strstr(b,"Seccomp:")||strstr(b,"NoNewPrivs:")||strstr(b,"CapEff:")||strstr(b,"CapPrm:")||strstr(b,"Uid:")||strstr(b,"Gid:"))printf("STATUS %s",b);fclose(f);}
static int run(const char *name,int traced,int suid,int action){int p[2],s,exec_seen=0,stops=0; if(pipe2(p,O_CLOEXEC))die("pipe"); pid_t id=fork();if(id<0)die("fork");if(!id){close(p[0]);if(setgroups(0,NULL)||setgid(2345)||setuid(1234))die("credentials");if(chdir("/work"))die("chdir");if(traced){if(ptrace(PTRACE_TRACEME,0,0,0)<0){int e=errno;write(p[1],&e,sizeof e);_exit(101);}raise(SIGSTOP);}if(action==1)kill(getpid(),SIGKILL);char *av[]={"chosen-argv0","work",(char*)name,NULL};char *ev[]={"DEMO=guest-value",NULL};execve(action==2?"/missing-file":suid?"/suid":"/init",av,ev);int e=errno;write(p[1],&e,sizeof e);_exit(102);}
close(p[1]);if(traced){if(waitpid(id,&s,0)!=id||!WIFSTOPPED(s)){printf("%s initial fail status=%x\n",name,s);return 1;}if(ptrace(PTRACE_SETOPTIONS,id,0,PTRACE_O_TRACEEXEC)<0)die("options");if(ptrace(PTRACE_CONT,id,0,0)<0)die("cont");}
for(;;){if(waitpid(id,&s,0)!=id)die("wait");if(WIFEXITED(s)||WIFSIGNALED(s))break;if(!WIFSTOPPED(s))die("unexpected wait");int sig=WSTOPSIG(s),event=(unsigned)s>>16;printf("OBS %s stop=%d event=%d\n",name,sig,event);if(event==PTRACE_EVENT_EXEC){exec_seen++;if(action==3 && kill(id,SIGTERM))die("signal");}else if(sig==SIGTERM)stops++;if(ptrace(PTRACE_CONT,id,0,(void*)(long)(sig==SIGTERM?SIGTERM:0))<0)die("continue");}
int e=0,n=read(p[0],&e,sizeof e);close(p[0]);printf("RESULT %s exec=%d errno_bytes=%d errno=%d exit=%d signal=%d term_stops=%d\n",name,exec_seen,n,e,WIFEXITED(s)?WEXITSTATUS(s):-1,WIFSIGNALED(s)?WTERMSIG(s):0,stops);if(traced && action==2)return !(exec_seen==0 && n==sizeof e && e==ENOENT);if(traced && action==1)return !(exec_seen==0&&n==0&&WIFSIGNALED(s)&&WTERMSIG(s)==SIGKILL);if(traced && action==3)return !(exec_seen==1&&stops==1&&WIFSIGNALED(s)&&WTERMSIG(s)==SIGTERM);return !((!traced||exec_seen==1)&&WIFEXITED(s)&&WEXITSTATUS(s)==42);}
int main(int argc,char **argv){setbuf(stdout,NULL);if(argc>1){char cwd[256];if(!getcwd(cwd,sizeof cwd))die("getcwd");printf("WORK scenario=%s argv0=%s env=%s cwd=%s uid=%d euid=%d gid=%d egid=%d\n",argv[2],argv[0],getenv("DEMO"),cwd,getuid(),geteuid(),getgid(),getegid());dump("/proc/self/status");return 42;}
mkdir("/proc",0755);if(mount("proc","/proc","proc",0,NULL))die("mount proc");mkdir("/work",0755);int in=open("/init",O_RDONLY),out=open("/suid",O_CREAT|O_WRONLY|O_TRUNC,0755);if(in<0||out<0)die("open copy");char b[8192];ssize_t n;while((n=read(in,b,sizeof b))>0){if(write(out,b,n)!=n)die("write copy");}if(n<0)die("read copy");close(in);close(out);if(chown("/suid",0,0)||chmod("/suid",04755))die("chmod suid");struct stat st;if(stat("/suid",&st))die("stat");printf("SUID mode=%o uid=%u\n",st.st_mode&07777,st.st_uid);dump("/proc/self/status");int fail=0;fail+=run("normal",1,0,0);fail+=run("failed-exec",1,0,2);fail+=run("pre-death",1,0,1);fail+=run("signal",1,0,3);fail+=run("suid-untraced",0,1,0);fail+=run("suid-traced",1,1,0);printf("FINAL failures=%d\n",fail);sync();reboot(RB_POWER_OFF);return fail?1:0;}

```

---

# CLOEXEC + waitid y proc connector en guest aislado

Resultado: **EOF + waitid sin evento de salida NO demuestra exec**. Se observó directamente un falso positivo tras SIGKILL antes de exec, sin pérdida del fd ni reaper concurrente. Además, el código del kernel cierra CLOEXEC antes de completar la carga ELF. No seleccionar este criterio como confirmación.

Fixture: mismo kernel 6.12.63 del fixture de control, SHA-256 `08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba`, con initramfs experimental propio, no agente. QEMU 11.1.4/KVM; GCC 16.2.1 estático; cpio 2.15/gzip 1.15; sin sudo, disco ni NIC. Guest root PID 1 para preparar fixture y escuchar netlink; LSM capability,selinux inicializado, Seccomp 0 en prueba anterior con mismo kernel. No se verificó SELinux enforcing. Directorio y logs `/tmp/nestlet-pipe-guest.QbKn05T7/`; fuente SHA-256 `68fe8b0771d22c747f3a201387510628b143bddfee5180bbf7f455430afdfb5a`, init `dd1bc1f115ac8ed255c8185c1819f683bcb7ec598bb3e10a55a8666c6f290f02`, initramfs `3c06b78f6015d76d8ae51480f2c9e3634207d3459ba03b9176a7921360d3d8a4`. Hashes identifican esta ejecución, no garantizan builds idénticos.

Reproducción con código exacto de abajo en `$D/probe.c`, directorio exclusivo propio:
```sh
D=$(mktemp -d /tmp/nestlet-pipe-guest.XXXXXXXX)
K=/tmp/nestlet-reviewfix.VwUaZlie/a/bzImage
printf '%s  %s\n' 08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba "$K" | sha256sum -c -
cc -static -O2 -Wall -o "$D/init" "$D/probe.c"
mkdir "$D/root"; cp "$D/init" "$D/root/init"
(cd "$D/root" && printf './init\0' | cpio --null -o -H newc --owner=0:0 2>/dev/null | gzip -n > "$D/initramfs.gz")
timeout -k 3s 45s qemu-system-x86_64 -enable-kvm -cpu host -m 256 -smp 2 -nodefaults -no-reboot -display none -serial stdio -monitor none -nic none -kernel "$K" -initrd "$D/initramfs.gz" -append 'console=ttyS0 panic=1' > "$D/guest.log" 2>&1
# Revisar líneas PIPE/WAIT/WORK/CONNECTOR/RESULT/DONE; QEMU exit 0 no implica corrección.
```

Resultado principal, QEMU 0:
```text
CONNECTOR socket=3 errno=0
CONNECTOR bind=0 errno=0
CONNECTOR subscribe=40 errno=0
CONNECTOR poll=1 errno=0
CONNECTOR response bytes=76 type=3
CONNECTOR event what=1 pid=1 tgid=1 expected=58
CONNECTOR event what=64 pid=58 tgid=58 expected=58
CONNECTOR event what=4 pid=58 tgid=58 expected=58
CONNECTOR event what=4 pid=58 tgid=58 expected=58
CONNECTOR event what=2 pid=58 tgid=58 expected=58
WORK fast argv0=child env=connector cwd=/ uid=1234 euid=0 gid=2345 egid=2345
CONNECTOR exec_found=1 held_pid=58 exit=42
AUDIT socket=3 errno=0
AUDIT bind=0 errno=0
AUDIT get_send=16 errno=0
AUDIT poll=1 errno=0
AUDIT response bytes=36 type=2 error=0
PIPE normal bytes=0 errno=0
WORK normal argv0=chosen-argv0 env=guest-value cwd=/work uid=1234 euid=1234 gid=2345 egid=2345
WAIT normal rc=0 errno=0 si_pid=0 code=0 status=0
RESULT normal exit=-1 signal=15
PIPE exec-fail bytes=4 errno=2
WAIT exec-fail rc=0 errno=0 si_pid=61 code=1 status=102
RESULT exec-fail exit=102 signal=0
PIPE kill-before-exec bytes=0 errno=0
WAIT kill-before-exec rc=0 errno=0 si_pid=62 code=2 status=9
RESULT kill-before-exec exit=-1 signal=9
WORK fast argv0=chosen-argv0 env=guest-value cwd=/work uid=1234 euid=1234 gid=2345 egid=2345
PIPE fast bytes=0 errno=0
WAIT fast rc=0 errno=0 si_pid=63 code=1 status=42
RESULT fast exit=42 signal=0
PIPE setuid bytes=0 errno=0
WORK setuid argv0=chosen-argv0 env=guest-value cwd=/work uid=1234 euid=0 gid=2345 egid=2345
WAIT setuid rc=0 errno=0 si_pid=0 code=0 status=0
RESULT setuid exit=-1 signal=15
PIPE kill-exiting-many-fds bytes=0 errno=0
WAIT kill-exiting-many-fds rc=0 errno=0 si_pid=65 code=2 status=9
RESULT kill-exiting-many-fds exit=-1 signal=9
PIPE kill-exiting-many-fds bytes=0 errno=0
WAIT kill-exiting-many-fds rc=0 errno=0 si_pid=66 code=2 status=9
RESULT kill-exiting-many-fds exit=-1 signal=9
PIPE kill-exiting-many-fds bytes=0 errno=0
WAIT kill-exiting-many-fds rc=0 errno=0 si_pid=67 code=2 status=9
RESULT kill-exiting-many-fds exit=-1 signal=9
DONE
```
Se repitió cinco veces el mismo initramfs; en 1/5 se produjo esta carrera (además de otra con versión anterior de la prueba):
```text
PIPE kill-before-exec bytes=0 errno=0
WAIT kill-before-exec rc=0 errno=0 si_pid=0 code=0 status=0
RESULT kill-before-exec exit=-1 signal=9
```
El hijo de este caso avisó por gate que estaba detenido antes de exec; el padre envió SIGKILL, leyó EOF y no obtuvo evento de salida aún; waitpid posteriormente confirmó SIGKILL. `si_pid=0` significa que aún no hay salida *waitable*, no prueba vida útil: cierre de descriptores durante muerte puede preceder a notificación/waitable. No había otro reaper. Otros intentos sí devolvieron salida ya disponible. Los 50.000 fd adicionales no fueron necesarios para el caso que reprodujo la carrera.

`exec-fail` comunica ENOENT completo, conocido; si falla escritura, registro parcial o falta de canal, incierto. `fast` fuerza espera de finalización antes de leer EOF: resultado 42 con EOF carece de prueba general de exec, porque el helper también podría terminar con ese mismo código. Aquí su línea WORK sí demuestra que el probe cooperativo entró en main, pero stdout no es una señal universal ni debe reservarse como protocolo de workloads arbitrarios. EOF con hijo ya terminado es incierto salvo evidencia independiente; rápidos pueden quedar inciertos. El proceso normal recibió SIGTERM y murió con señal 15, sin parada de tracer. El setuid no trazado observó euid 0 cuando el proceso llegó a main. No se verificó file capabilities.

El padre creó pipe O_CLOEXEC y cerró su escritura, hijo único sin fork/dup/cierre deliberado salvo kernel o salida; fuga de escritura a padre/otro descendiente retrasa EOF y puede bloquear (requiere deadline), cierre indebido puede causar EOF falso aun vivo, y una escritura incompleta es incierta. El PID retenido por hijo no reapado evita reciclaje hasta reap; `WNOWAIT` no impide que otro hilo/reaper lo recoja: hay que coordinar wait y evitar SIGCHLD ignorado/SA_NOCLDWAIT. Incluso sin ese problema, la carrera demostrada invalida la condición.

Fuente exacta upstream estable correspondiente a versión del kernel fixture (no se comprobó que el binario fixture sea bit a bit ese árbol): [fs/exec.c v6.12.63](https://github.com/gregkh/linux/blob/v6.12.63/fs/exec.c#L1225-L1340) marca point_of_no_return y llama `do_close_on_exec()` dentro de `begin_new_exec`; [binfmt_elf.c](https://github.com/gregkh/linux/blob/v6.12.63/fs/binfmt_elf.c#L995-L1030) aún debe completar `setup_arg_pages`, que puede fallar; también [create_elf_tables](https://github.com/gregkh/linux/blob/v6.12.63/fs/binfmt_elf.c#L1270-L1295) puede fallar. Por tanto EOF y waitid sin salida pueden coincidir con exec aún en curso, incluso sin muerte previa. No se indujo ese fallo tardío. [exec_binprm](https://github.com/gregkh/linux/blob/v6.12.63/fs/exec.c#L1795-L1855) emite `proc_exec_connector` después de que carga binaria termine correctamente; evento no prueba entrada en main ni readiness.

## Proc connector

El kernel permitió socket NETLINK_CONNECTOR, bind y subscribe como guest root, y el listener recibió PROC_EVENT_EXEC what=2 con PID y TGID iguales al hijo conocido. El hijo cambió a uid 1234/gid 2345 y ejecutó `/suid`; se observó euid 0 y salida 42 con listener activo: en ese caso el listener no suprimió setuid. El supervisor mantuvo al hijo sin recoger hasta leer evento y `waitid(WNOWAIT)`, reservando su PID. La ejecución no instaló software ni alteró reglas audit. `AUDIT_GET` recibió ACK éxito, no se leyó estado audit ni se comprobó emisión de eventos audit; no se puede recomendar audit con esta evidencia.

Proc connector es candidato, no garantía: [cn_proc.c](https://github.com/gregkh/linux/blob/v6.12.63/drivers/connector/cn_proc.c) indica que el envío puede fallar y usa GFP_NOWAIT, secuencias por CPU y eventos con PID global; netlink puede perder mensajes o desbordarse. Suscribirse y validar ACK antes de liberar hijo; coordinar PID no reapado, proteger contra mensajes obsoletos de PID previamente reutilizados y namespaces, validar origen/tamaño/tipo del mensaje, vigilar pérdidas; un diseño candidato puede bloquear al hijo antes de exec, recoger tiempo CLOCK_MONOTONIC tras fork, filtrar evento por PID/TGID y timestamp posterior a ese punto y solo entonces liberar (requiere verificar reloj, orden y condiciones en la implementación). Suscripción recién creada también limita historial. La prueba aún no valida esa correlación frente a reutilización previa, pérdida, múltiples procesos o condición maliciosa. Al fallar suscripción, perder mensajes/ack, supervisor o no recibir evento, estado incierto; no inferir pre-exec por ausencia ni reintentar a ciegas. El mecanismo requiere CONFIG_CONNECTOR/PROC_EVENTS y acceso netlink permitido; código upstream de cn_proc ignora solicitudes fuera de namespaces iniciales de user y pid. Se probó únicamente guest root con capacidades completas; no se ha medido conjunto mínimo de privilegios ni probado LSM/seccomp restrictivos. El cliente v1 no se integró; el evento no valida protocolo ni seguridad.

## Código exacto
```c
#define _GNU_SOURCE
#include <sys/wait.h>
#include <sys/mount.h>
#include <sys/reboot.h>
#include <sys/stat.h>
#include <sys/resource.h>
#include <unistd.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <grp.h>
#include <sys/socket.h>
#include <poll.h>
#include <linux/netlink.h>
#include <linux/connector.h>
#include <linux/cn_proc.h>
#include <linux/audit.h>
static void die(const char*s){perror(s);_exit(100);}
static void connectors(void){
 int fd=socket(AF_NETLINK,SOCK_DGRAM,NETLINK_CONNECTOR);
 printf("CONNECTOR socket=%d errno=%d\n",fd,fd<0?errno:0);
 if(fd>=0){struct sockaddr_nl a={.nl_family=AF_NETLINK,.nl_pid=getpid(),.nl_groups=CN_IDX_PROC};int r=bind(fd,(void*)&a,sizeof a);printf("CONNECTOR bind=%d errno=%d\n",r,r<0?errno:0);
 if(!r){struct {struct nlmsghdr n; struct cn_msg c; enum proc_cn_mcast_op op;} m={0};m.n.nlmsg_len=sizeof m;m.n.nlmsg_type=NLMSG_DONE;m.c.id.idx=CN_IDX_PROC;m.c.id.val=CN_VAL_PROC;m.c.len=sizeof m.op;m.op=PROC_CN_MCAST_LISTEN;struct sockaddr_nl dst={.nl_family=AF_NETLINK};r=sendto(fd,&m,sizeof m,0,(void*)&dst,sizeof dst);printf("CONNECTOR subscribe=%d errno=%d\n",r,r<0?errno:0);struct pollfd p={fd,POLLIN,0};r=poll(&p,1,1000);printf("CONNECTOR poll=%d errno=%d\n",r,r<0?errno:0);if(r>0){char b[1024];r=recv(fd,b,sizeof b,0);if(r>=(int)sizeof(struct nlmsghdr)){struct nlmsghdr *n=(void*)b;printf("CONNECTOR response bytes=%d type=%u",r,n->nlmsg_type);if(n->nlmsg_type==NLMSG_ERROR && r>=(int)(NLMSG_LENGTH(sizeof(struct nlmsgerr))))printf(" error=%d",((struct nlmsgerr*)NLMSG_DATA(n))->error);puts("");}}
 pid_t child=fork();if(child<0)die("fork connector");if(!child){if(setgroups(0,NULL)||setgid(2345)||setuid(1234))die("connector cred");char *av[]={"child","work","fast",NULL};char *ev[]={"DEMO=connector",NULL};execve("/suid",av,ev);_exit(102);}int found=0;for(int tries=0;tries<8&&!found;tries++){struct pollfd q={fd,POLLIN,0};if(poll(&q,1,1000)<=0)break;char b[1024];int z=recv(fd,b,sizeof b,0);if(z<(int)(NLMSG_HDRLEN+sizeof(struct cn_msg)+sizeof(struct proc_event)))continue;struct nlmsghdr *h=(void*)b;struct cn_msg *c=NLMSG_DATA(h);struct proc_event *e=(void*)c->data;printf("CONNECTOR event what=%u pid=%d tgid=%d expected=%d\n",e->what,e->event_data.exec.process_pid,e->event_data.exec.process_tgid,child);if(e->what==PROC_EVENT_EXEC&&e->event_data.exec.process_pid==child&&e->event_data.exec.process_tgid==child)found=1;}siginfo_t si={0};if(waitid(P_PID,child,&si,WEXITED|WNOWAIT))die("wait connector");printf("CONNECTOR exec_found=%d held_pid=%d exit=%d\n",found,si.si_pid,si.si_status);if(waitpid(child,NULL,0)!=child)die("reap connector");
 }close(fd);}
 fd=socket(AF_NETLINK,SOCK_RAW,NETLINK_AUDIT);printf("AUDIT socket=%d errno=%d\n",fd,fd<0?errno:0);if(fd>=0){struct sockaddr_nl a={.nl_family=AF_NETLINK};int r=bind(fd,(void*)&a,sizeof a);printf("AUDIT bind=%d errno=%d\n",r,r<0?errno:0);if(!r){struct nlmsghdr n={.nlmsg_len=NLMSG_LENGTH(0),.nlmsg_type=AUDIT_GET,.nlmsg_flags=NLM_F_REQUEST|NLM_F_ACK,.nlmsg_seq=1};struct sockaddr_nl dst={.nl_family=AF_NETLINK};r=sendto(fd,&n,n.nlmsg_len,0,(void*)&dst,sizeof dst);printf("AUDIT get_send=%d errno=%d\n",r,r<0?errno:0);struct pollfd p={fd,POLLIN,0};r=poll(&p,1,1000);printf("AUDIT poll=%d errno=%d\n",r,r<0?errno:0);if(r>0){char b[1024];r=recv(fd,b,sizeof b,0);if(r>=(int)sizeof(struct nlmsghdr)){struct nlmsghdr *h=(void*)b;printf("AUDIT response bytes=%d type=%u",r,h->nlmsg_type);if(h->nlmsg_type==NLMSG_ERROR&&r>=(int)NLMSG_LENGTH(sizeof(struct nlmsgerr)))printf(" error=%d",((struct nlmsgerr*)NLMSG_DATA(h))->error);puts("");}}}close(fd);}
}
static void state(pid_t id,const char *label){siginfo_t i={0};int r=waitid(P_PID,id,&i,WEXITED|WNOHANG|WNOWAIT);printf("WAIT %s rc=%d errno=%d si_pid=%d code=%d status=%d\n",label,r,r<0?errno:0,i.si_pid,i.si_code,i.si_status);}
static void run(const char *name,int mode){int p[2],gate[2],s,err=0,n; if(pipe2(p,O_CLOEXEC)||pipe2(gate,O_CLOEXEC))die("pipe"); pid_t id=fork();if(id<0)die("fork");if(!id){close(p[0]);close(gate[0]);if(mode==5){for(int i=0;i<50000;i++)if(open("/init",O_RDONLY)<0)die("open-many");}if(mode==2||mode==5){write(gate[1],"r",1);for(;;)pause();}if(setgroups(0,NULL)||setgid(2345)||setuid(1234))die("cred");if(chdir("/work"))die("cwd");char *av[]={"chosen-argv0","work",(char*)name,NULL};char *ev[]={"DEMO=guest-value",NULL};execve(mode==1?"/missing-file":mode==4?"/suid":"/init",av,ev);err=errno;write(p[1],&err,sizeof err);_exit(102);}
close(p[1]);close(gate[1]);if(mode==2||mode==5){char c;if(read(gate[0],&c,1)!=1)die("gate");if(kill(id,SIGKILL))die("kill pre");} close(gate[0]);if(mode==3){siginfo_t i={0};if(waitid(P_PID,id,&i,WEXITED|WNOWAIT))die("wait fast");}n=read(p[0],&err,sizeof err);close(p[0]);printf("PIPE %s bytes=%d errno=%d\n",name,n,err);state(id,name);if(mode==0||mode==4){if(kill(id,SIGTERM))die("kill post");}if(waitpid(id,&s,0)!=id)die("reap");printf("RESULT %s exit=%d signal=%d\n",name,WIFEXITED(s)?WEXITSTATUS(s):-1,WIFSIGNALED(s)?WTERMSIG(s):0);}
int main(int argc,char **argv){setbuf(stdout,NULL);if(argc>1){char cwd[256];if(!getcwd(cwd,sizeof cwd))die("cwd");printf("WORK %s argv0=%s env=%s cwd=%s uid=%d euid=%d gid=%d egid=%d\n",argv[2],argv[0],getenv("DEMO"),cwd,getuid(),geteuid(),getgid(),getegid());if(!strcmp(argv[2],"fast"))return 42;for(;;)pause();}
struct rlimit lim={131072,131072};if(setrlimit(RLIMIT_NOFILE,&lim))die("rlimit");mkdir("/work",0755);int in=open("/init",O_RDONLY),out=open("/suid",O_CREAT|O_WRONLY|O_TRUNC,0755);if(in<0||out<0)die("copy open");char b[8192];ssize_t n;while((n=read(in,b,sizeof b))>0)if(write(out,b,n)!=n)die("copy write");if(n<0)die("copy read");close(in);close(out);if(chown("/suid",0,0)||chmod("/suid",04755))die("suid");connectors();run("normal",0);run("exec-fail",1);run("kill-before-exec",2);run("fast",3);run("setuid",4);for(int i=0;i<3;i++)run("kill-exiting-many-fds",5);puts("DONE");sync();reboot(RB_POWER_OFF);return 0;}

```

---

# Proc connector: correlación, privilegios y pérdida en guest

Conclusión: candidato para confirmación positiva de exec sin ptrace en este kernel, **no garantía completa ni selección lista para producción**. Se observan éxito rápido correlacionado, fallo conocido y ENOBUFS real. Eventos no recibidos, fallos de subscripción, pérdida, mensajes inválidos y deadlines deben conservar estado incierto. El experimento no demuestra ausencia universal de falsos positivos ni integra el protocolo.

## Entorno y reproducción

Guest propio con kernel fixture Linux 6.12.63 `/tmp/nestlet-reviewfix.VwUaZlie/a/bzImage` SHA-256 `08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba`, initramfs experimental, QEMU 11.1.4 KVM, host GCC 16.2.1 estático, cpio 2.15/gzip 1.15; 256 MiB, 2 vCPU, red y disco ausentes, sin sudo. El agente real no se ejecutó. Fuente exacta abajo y archivos en `/tmp/nestlet-connector-guest.5UjCo4mL/`: source SHA-256 `65c6a213f8a284177ceb539509eb24ba04b04cc647b6a35bc721a42a9c787384`, init `a244411ea5b11ccb2192f8732055f7feb06ef728ff9d1452b9f1883dd71d0173`, initramfs `30091735eb4614973a99416741ecd771680848c6e73e499cedad6f3948fa723f`. Hashes identifican esta ejecución, no certifican builds reproducibles byte a byte.

```sh
D=$(mktemp -d /tmp/nestlet-connector-guest.XXXXXXXX)
K=/tmp/nestlet-reviewfix.VwUaZlie/a/bzImage
# Guardar el código de abajo como $D/probe.c
printf '%s  %s\n' 08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba "$K" | sha256sum -c -
cc -static -O2 -Wall -o "$D/init" "$D/probe.c"
mkdir "$D/root"; cp "$D/init" "$D/root/init"
(cd "$D/root" && printf './init\0' | cpio --null -o -H newc --owner=0:0 2>/dev/null | gzip -n > "$D/initramfs.gz")
timeout -k 3s 45s qemu-system-x86_64 -enable-kvm -cpu host -m 256 -smp 2 -nodefaults -no-reboot -display none -serial stdio -monitor none -nic none -kernel "$K" -initrd "$D/initramfs.gz" -append 'console=ttyS0 panic=1' > "$D/guest.log" 2>&1
# QEMU 0 no basta: examinar líneas UNPRIV/CORR/FLOOD/DONE.
```

QEMU 0; extracto real (las líneas de kernel y stdout pueden intercalarse):
```text
UNPRIV socket=3 errno=0
UNPRIV bind=0 errno=0
UNPRIV subscribe=40 errno=0
UNPRIV ACK sender=0[    0.447143] init (59) used greatest stack depth: 14160 bytes left
WORK argv0=unpriv-child uid=1234 euid=1234
UNPRIV event exec_pid=59 expected=59
UNPRIV found=1 held_pid=59 status=42
CORR socket=3 errno=0
CORR bind=0 errno=0
CORR subscribe=40 errno=0
CORR ACK sender=0 what=0 err=0
WORK argv0=old uid=0 euid=0
CORR decoy pid=60 reaped before child
CORR gate a=61 b=62 barrier=362428180 synthetic_old_same_pid_match=0
CORR exec pid=60 tgid=60 ts=361563310 stale=1
WORK argv0=fast [    0.452204] init (61) used greatest stack depth: 13728 bytes left
CORR exec pid=61 tgid=61 ts=363152690 stale=0
CORR outcome exec_a=1 exec_b=0 lost=0 error_bytes=4 errno=2 held_a=61 status_a=42 held_b=62 status_b=102
FLOOD socket=3 errno=0
FLOOD bind=0 errno=0
FLOOD subscribe=40 errno=0
FLOOD ACK sender=0 what=0 err=0
FLOOD rcvbuf=8192
FLOOD first_recv=-1 errno=105
DONE
```

## Interpretación

- Tras bajar a uid 1234 y gid 2345 y limpiar grupos, proceso sin capacidades elevadas por la transición de credenciales abrió socket, bind, subscribe y recibió ACK `PROC_EVENT_NONE` con errno 0 y origen netlink kernel; recibió `PROC_EVENT_EXEC` de su hijo no privilegiado y lo retuvo sin recoger (`WNOWAIT`) hasta correlacionarlo. El código de prueba no imprime CapEff; inferencia de credenciales no equivale a medir cualquier conjunto de capabilities o política. En este guest no hizo falta uid 0 ni CAP_NET_ADMIN para este listener. No extrapolar a LSM/seccomp o políticas distintas. El guest padre root necesita permisos para las operaciones de su fixture, no necesariamente para escuchar.
- Antes de dos hijos concurrentes con gate hubo un exec de señuelo ya recogido cuyo evento quedó en la cola. Tras ambos fork y antes de liberar gate, el padre tomó `CLOCK_MONOTONIC`; el evento anterior con PID 60 tuvo timestamp inferior a barrera, y éxito rápido PID 61 mayor; el PID 62 produjo errno ENOENT completo y no se vio evento durante deadline 1,5 s. Se retuvieron ambos sin reap hasta procesar eventos. No se indujo reutilización real de mismo PID: una prueba sintética alimenta el mismo predicado con PID actual y timestamp anterior y lo rechaza; **eso no valida la carrera real de reciclaje**. Con WNOWAIT y sin reaper paralelo, un PID de hijo retenido no se recicla, pero puede haber un evento de una vida anterior ya en cola, de ahí barrera. El predicado experimental usa `>=` y por tanto aceptaría un evento antiguo con timestamp exactamente igual a la barrera; la prueba sintética solo comprueba uno estrictamente anterior, por lo que este predicado no es seguro para producción. `CLOCK_MONOTONIC` y timestamp kernel `ktime_get_ns` deben compartir dominio/namespace de tiempo; este caso usa namespace inicial y no prueba otros. Coordinar todos los reapers, reservar PID hasta cierre de correlación, subscribirse antes de liberar, usar comparación estricta `event_timestamp > barrier` (igualdad es ambigua), validar timestamp, origen y estructura; cambios de PID por exec multihilo no se probaron. Usar control exclusivo del helper antes del exec solicitado.
- Se redujo SO_RCVBUF a 4096 solicitado/8192 efectivo y se lanzaron y recogieron secuencialmente 500 hijos propios sin leer el socket. Primera recepción devolvió -1/errno 105 `ENOBUFS`: pérdida real, no simulada. No asumir que todas las pérdidas son detectables: [cn_proc.c](https://github.com/gregkh/linux/blob/v6.12.63/drivers/connector/cn_proc.c) llama envío GFP_NOWAIT y admite fallo sin envío; [connector.c](https://github.com/gregkh/linux/blob/v6.12.63/drivers/connector/connector.c) puede fallar asignación previa a la cola. No convertir ausencia o secuencia aparentemente completa en fallo conocido; `ENOBUFS`, socket roto, truncamiento, deadline, reinicio y ACK perdido dejan inciertas las operaciones afectadas. Evento positivo correctamente validado puede aportar evidencia incluso con pérdidas de otros eventos, sujeto a correlación robusta; no se ha probado comportamiento bajo saturación mientras correlaciona.
- El resultado setuid comparado en la sección «CLOEXEC + waitid y proc connector en guest aislado»: listener proc connector activo vio evento del hijo que cambió a uid 1234 y ejecutó `/suid`, que observó euid 0; ptrace, por contraste, suprimió elevación en la sección «Ptrace en guest QEMU aislado». No se probó combinación de setuid con esta nueva prueba concurrente, file capabilities, otros formatos binarios, señales generales ni seguridad.

## Requisitos concretos y límites

[Configuración upstream 6.12.63](https://github.com/gregkh/linux/blob/v6.12.63/drivers/connector/Kconfig): `CONFIG_NET`, `CONFIG_CONNECTOR=y`, `CONFIG_PROC_EVENTS=y` (PROC_EVENTS depende de CONNECTOR=y). La recepción observada prueba disponibilidad en fixture, no exporta su `.config` ni otros kernels. [connector.c](https://github.com/gregkh/linux/blob/v6.12.63/drivers/connector/connector.c) permite non-root para CN_IDX_PROC; [cn_proc.c](https://github.com/gregkh/linux/blob/v6.12.63/drivers/connector/cn_proc.c) ignora solicitudes fuera de namespaces iniciales de user y pid y emite PIDs en namespace inicial; red también importa porque socket kernel de connector se crea en `init_net`. Asegurar acceso desde namespace adecuado y verificar restricciones, caso contrario ACK ausente/error => incierto. No se probó fuera del namespace inicial ni se probó la regla con LSM/seccomp restrictivos.

Por [fs/exec.c](https://github.com/gregkh/linux/blob/v6.12.63/fs/exec.c) `proc_exec_connector` sucede tras carga exitosa, pero antes de retorno a userspace: prueba transición kernel, no que `main`/readiness sucedió. Un canal exclusivo de error por etapa, con registros completos, permite diagnosticar fallo conocido independientemente del evento; no inferir por EOF + waitid. El pequeño harness experimental no es parser seguro: no valida completamente longitudes del datagrama/cn_msg, secuencias/ACK, identidad ni errores de todos los syscalls; es evidencia acotada, no código de producción. No se revisó seguridad.

## Código exacto
```c
#define _GNU_SOURCE
#include <sys/socket.h>
#include <sys/wait.h>
#include <sys/reboot.h>
#include <sys/stat.h>
#include <linux/netlink.h>
#include <linux/connector.h>
#include <linux/cn_proc.h>
#include <unistd.h>
#include <poll.h>
#include <time.h>
#include <signal.h>
#include <fcntl.h>
#include <grp.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static void die(const char*s){perror(s);_exit(100);}
static unsigned long long now(void){struct timespec t;if(clock_gettime(CLOCK_MONOTONIC,&t))die("clock");return (unsigned long long)t.tv_sec*1000000000+t.tv_nsec;}
static int conn(const char *label){int fd=socket(AF_NETLINK,SOCK_DGRAM|SOCK_CLOEXEC,NETLINK_CONNECTOR);printf("%s socket=%d errno=%d\n",label,fd,fd<0?errno:0);if(fd<0)return -1;struct sockaddr_nl a={.nl_family=AF_NETLINK,.nl_pid=getpid(),.nl_groups=CN_IDX_PROC};int r=bind(fd,(void*)&a,sizeof a);printf("%s bind=%d errno=%d\n",label,r,r<0?errno:0);if(r<0){close(fd);return -1;}struct {struct nlmsghdr n; struct cn_msg c; enum proc_cn_mcast_op op;} m={0};m.n.nlmsg_len=sizeof m;m.n.nlmsg_type=NLMSG_DONE;m.c.id.idx=CN_IDX_PROC;m.c.id.val=CN_VAL_PROC;m.c.len=sizeof m.op;m.op=PROC_CN_MCAST_LISTEN;struct sockaddr_nl dst={.nl_family=AF_NETLINK};r=sendto(fd,&m,sizeof m,0,(void*)&dst,sizeof dst);printf("%s subscribe=%d errno=%d\n",label,r,r<0?errno:0);if(r<0){close(fd);return -1;}struct pollfd p={fd,POLLIN,0};if(poll(&p,1,1000)<=0){printf("%s ACK timeout\n",label);close(fd);return -1;}char buf[1024];struct sockaddr_nl from={0};socklen_t z=sizeof from;r=recvfrom(fd,buf,sizeof buf,0,(void*)&from,&z);if(r<(int)(NLMSG_HDRLEN+sizeof(struct cn_msg)+sizeof(struct proc_event))){printf("%s ACK invalid bytes=%d\n",label,r);close(fd);return -1;}struct nlmsghdr *h=(void*)buf;struct cn_msg *c=NLMSG_DATA(h);struct proc_event *e=(void*)c->data;printf("%s ACK sender=%u what=%u err=%u\n",label,from.nl_pid,e->what,e->event_data.ack.err);if(from.nl_pid||h->nlmsg_type!=NLMSG_DONE||e->what!=PROC_EVENT_NONE||e->event_data.ack.err){close(fd);return -1;}return fd;}
static void unpriv(void){pid_t p=fork();if(!p){if(setgroups(0,NULL)||setgid(2345)||setuid(1234))die("drop");int x=conn("UNPRIV");if(x>=0){pid_t c=fork();if(!c){execl("/init","unpriv-child","work",NULL);_exit(101);}int found=0;for(int n=0;n<10&&!found;n++){struct pollfd f={x,POLLIN,0};if(poll(&f,1,1000)<=0)break;char b[1024];struct sockaddr_nl from={0};socklen_t z=sizeof from;int r=recvfrom(x,b,sizeof b,0,(void*)&from,&z);if(r<(int)(NLMSG_HDRLEN+sizeof(struct cn_msg)+sizeof(struct proc_event))||from.nl_pid)continue;struct cn_msg *m=NLMSG_DATA((struct nlmsghdr*)b);struct proc_event *e=(void*)m->data;if(e->what==PROC_EVENT_EXEC&&e->event_data.exec.process_pid==c){found=1;printf("UNPRIV event exec_pid=%d expected=%d\n",e->event_data.exec.process_pid,c);}}siginfo_t i={0};if(waitid(P_PID,c,&i,WEXITED|WNOWAIT))die("unpriv wait");printf("UNPRIV found=%d held_pid=%d status=%d\n",found,i.si_pid,i.si_status);waitpid(c,NULL,0);close(x);}_exit(0);}waitpid(p,NULL,0);}
static void flood(void){int fd=conn("FLOOD");if(fd<0)return;int n=4096;if(setsockopt(fd,SOL_SOCKET,SO_RCVBUF,&n,sizeof n))die("setsockopt");socklen_t l=sizeof n;getsockopt(fd,SOL_SOCKET,SO_RCVBUF,&n,&l);printf("FLOOD rcvbuf=%d\n",n);for(int i=0;i<500;i++){pid_t p=fork();if(p<0)die("flood fork");if(!p)_exit(0);if(waitpid(p,NULL,0)!=p)die("flood wait");}char b[512];int r=recv(fd,b,sizeof b,MSG_DONTWAIT);printf("FLOOD first_recv=%d errno=%d\n",r,r<0?errno:0);close(fd);}
static int matches(struct proc_event *e,pid_t p,unsigned long long after){return e->what==PROC_EVENT_EXEC&&e->event_data.exec.process_pid==p&&e->event_data.exec.process_tgid==p&&e->timestamp_ns>=after;}
static void race(void){int fd=conn("CORR");if(fd<0)return;pid_t decoy=fork();if(!decoy){execl("/init","old","work",NULL);_exit(101);}if(decoy<0)die("decoy");int status;waitpid(decoy,&status,0);printf("CORR decoy pid=%d reaped before child\n",decoy);
 int g[2],ep[2];if(pipe(g)||pipe2(ep,O_CLOEXEC))die("pipe");pid_t a=fork();if(a<0)die("fork a");if(!a){close(g[1]);close(ep[0]);char x;if(read(g[0],&x,1)!=1)_exit(110);execl("/init","fast","work",NULL);int e=errno;write(ep[1],&e,4);_exit(101);}pid_t b=fork();if(b<0)die("fork b");if(!b){close(g[1]);close(ep[0]);char x;if(read(g[0],&x,1)!=1)_exit(110);execl("/missing","fail",NULL);int e=errno;write(ep[1],&e,4);_exit(102);}close(g[0]);close(ep[1]);unsigned long long start=now();struct proc_event fake={0};fake.what=PROC_EVENT_EXEC;fake.timestamp_ns=start-1;fake.event_data.exec.process_pid=a;fake.event_data.exec.process_tgid=a;printf("CORR gate a=%d b=%d barrier=%llu synthetic_old_same_pid_match=%d\n",a,b,start,matches(&fake,a,start));if(write(g[1],"xx",2)!=2)die("release");close(g[1]);int gota=0,gotb=0,lost=0;unsigned long long deadline=now()+1500000000ULL;while(now()<deadline){struct pollfd f={fd,POLLIN,0};int r=poll(&f,1,100);if(r<0){if(errno==EINTR)continue;die("poll");}if(!r)continue;char buf[1024];struct sockaddr_nl from={0};socklen_t len=sizeof from;r=recvfrom(fd,buf,sizeof buf,0,(void*)&from,&len);if(r<0){printf("CORR recv_errno=%d\n",errno);lost=1;break;}if(from.nl_pid||r<(int)(NLMSG_HDRLEN+sizeof(struct cn_msg)+sizeof(struct proc_event)))continue;struct nlmsghdr*h=(void*)buf;struct cn_msg*c=NLMSG_DATA(h);struct proc_event*e=(void*)c->data;if(e->what!=PROC_EVENT_EXEC)continue;printf("CORR exec pid=%d tgid=%d ts=%llu stale=%d\n",e->event_data.exec.process_pid,e->event_data.exec.process_tgid,(unsigned long long)e->timestamp_ns,e->timestamp_ns<start);if(matches(e,a,start))gota++;if(matches(e,b,start))gotb++;}
 int e=0,n=read(ep[0],&e,4);close(ep[0]);siginfo_t x={0},y={0};if(waitid(P_PID,a,&x,WEXITED|WNOWAIT)||waitid(P_PID,b,&y,WEXITED|WNOWAIT))die("waitid");printf("CORR outcome exec_a=%d exec_b=%d lost=%d error_bytes=%d errno=%d held_a=%d status_a=%d held_b=%d status_b=%d\n",gota,gotb,lost,n,e,x.si_pid,x.si_status,y.si_pid,y.si_status);waitpid(a,NULL,0);waitpid(b,NULL,0);close(fd);}
int main(int argc,char **argv){setbuf(stdout,NULL);if(argc>1){printf("WORK argv0=%s uid=%d euid=%d\n",argv[0],getuid(),geteuid());return 42;}unpriv();race();flood();puts("DONE");sync();reboot(RB_POWER_OFF);return 0;}

```
