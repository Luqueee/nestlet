use std::{io, path::Path, time::Duration};

use super::{args::COMPLETIONS, connect, wire};

/// Leaves room for the process itself within the second a prompt may wait.
const MACHINES_TIMEOUT: Duration = Duration::from_millis(800);

pub(super) fn print(shell: &str) -> io::Result<()> {
    print!("{}", script(shell)?);
    Ok(())
}

/// Print what completion offers for a machine, one per line; nothing when the host does not answer.
pub(super) async fn machines(socket: &Path, state: Option<wire::MachineState>) {
    let list = async { connect(socket).await.ok()?.list().await.ok() };
    if let Ok(Some(response)) = tokio::time::timeout(MACHINES_TIMEOUT, list).await {
        for word in response.machines.iter().filter_map(|m| offered(m, state)) {
            println!("{word}");
        }
    }
}

/// The name, or the ID when the name could be expanded by the shell or read as an option.
fn offered(machine: &wire::Machine, state: Option<wire::MachineState>) -> Option<&str> {
    let plain = |word: &str| {
        !word.is_empty()
            && !word.starts_with('-')
            && word
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    let listed = match state {
        Some(state) => machine.state == state as i32,
        None => machine.state != wire::MachineState::Destroyed as i32,
    };
    [&machine.name, &machine.machine_id]
        .into_iter()
        .map(String::as_str)
        .find(|word| listed && plain(word))
}

fn script(shell: &str) -> io::Result<String> {
    let mut cases = String::new();
    for (context, words) in COMPLETIONS {
        let key = if context.is_empty() {
            ":".to_owned()
        } else if let Some((command, sub)) = context.split_once(' ') {
            format!("{command}:{sub}")
        } else if matches!(*context, "daemon" | "volume" | "snapshots") {
            format!("{context}:")
        } else {
            format!("{context}:*")
        };
        // Branch builds are for Linux: elsewhere the parser takes `--branch` only to refuse it.
        let words: Vec<&str> = words
            .iter()
            .copied()
            .filter(|word| cfg!(target_os = "linux") || *word != "--branch")
            .collect();
        let words = words.join(" ");
        match shell {
            "bash" => cases.push_str(&format!("    {key}) words=\"{words}\";;\n")),
            "zsh" => cases.push_str(&format!("    {key}) candidates=({words});;\n")),
            "fish" => cases.push_str(&format!("    case '{key}'\n      set candidates {words}\n")),
            _ => {
                return Err(io::Error::other(
                    "unsupported shell; choose bash, zsh or fish",
                ));
            }
        }
    }
    let template = match shell {
        "bash" => BASH,
        "zsh" => ZSH,
        "fish" => FISH,
        _ => {
            return Err(io::Error::other(
                "unsupported shell; choose bash, zsh or fish",
            ));
        }
    };
    Ok(template.replace("@CASES@", &cases))
}

const BASH: &str = r#"_nestlet_complete() {
  local cur="${COMP_WORDS[COMP_CWORD]}" prev="${COMP_WORDS[COMP_CWORD-1]}" cmd="" sub="" machine="" word skip=0 i
  local -a host=()
  COMPREPLY=()
  for ((i=1; i<COMP_CWORD; i++)); do
    word="${COMP_WORDS[i]}"
    if ((skip)); then
      if [[ "$word" == "=" ]]; then continue; fi
      if [[ -z "$cmd" ]]; then host=(--host "$word"); fi
      skip=0; continue
    fi
    if [[ -z "$cmd" && "$word" == --host ]]; then skip=1; continue; fi
    if [[ -z "$cmd" ]]; then cmd="$word"; continue; fi
    if [[ "$word" == -- ]]; then return; fi
    case "$cmd" in run|exec|start|stop|rm|snapshot|fork)
      case "$word" in
        --name|--volume|--snapshot|--volume-mode) skip=1;;
        -*) ;;
        *) if [[ "$cmd" == run || "$cmd" == exec ]]; then return; fi; machine="$word";;
      esac;;
    esac
    if [[ -z "$sub" && ( "$cmd" == daemon || "$cmd" == volume || "$cmd" == snapshots ) ]]; then sub="$word"; fi
  done
  if [[ "$prev" == --volume-mode ]]; then COMPREPLY=( $(compgen -W "shared copy" -- "$cur") ); return; fi
  if [[ "$prev" == --channel ]]; then COMPREPLY=( $(compgen -W "stable dev" -- "$cur") ); return; fi
  case "$prev" in --host|--assets|--path|--name|--volume|--snapshot|--branch|--exclude) return;; esac
  local words="" state=""
  if [[ "$cmd" == cp && "$cur" != -* ]]; then
    # Bash splits `MACHINE:PATH` at the colon; paths in a machine are not completed.
    if [[ "$cur" == : || "$prev" == : ]]; then return; fi
    local IFS=$'\n'
    words="$(command nestlet "${host[@]}" completion machines running 2>/dev/null </dev/null)"
    COMPREPLY=( $(compgen -W "$words" -S : -- "$cur") )
    local offered=${#COMPREPLY[@]}
    COMPREPLY+=( $(compgen -f -- "$cur") )
    compopt -o filenames 2>/dev/null
    if ((offered == 1 && ${#COMPREPLY[@]} == 1)); then compopt -o nospace 2>/dev/null; fi
    return
  fi
  if [[ -z "$machine" && "$cur" != -* ]]; then
    case "$cmd" in exec|stop) state=running;; start) state=stopped;; esac
    case "$cmd" in exec|start|stop|rm|snapshot|fork)
      words="$(command nestlet "${host[@]}" completion machines $state 2>/dev/null </dev/null)";;
    esac
    if [[ -n "$words" ]]; then COMPREPLY=( $(compgen -W "$words" -- "$cur") ); return; fi
  fi
  case "$cmd:$sub" in
@CASES@    *) words="--help";;
  esac
  COMPREPLY=( $(compgen -W "$words" -- "$cur") )
}
complete -F _nestlet_complete nestlet
"#;

const ZSH: &str = r#"_nestlet_complete() {
  local cmd='' sub='' machine='' state='' word skip=0 i
  local -a candidates host
  for ((i=2; i<CURRENT; i++)); do
    word=${words[i]}
    if ((skip)); then
      if [[ -z $cmd ]]; then host=(--host $word); fi
      skip=0; continue
    fi
    if [[ -z $cmd && $word == --host ]]; then skip=1; continue; fi
    if [[ -z $cmd && $word == --host=* ]]; then host=($word); continue; fi
    if [[ -z $cmd ]]; then cmd=$word; continue; fi
    if [[ $word == -- ]]; then return; fi
    case $cmd in run|exec|start|stop|rm|snapshot|fork)
      case $word in
        --name|--volume|--snapshot|--volume-mode) skip=1;;
        -*) ;;
        *) if [[ $cmd == run || $cmd == exec ]]; then return; fi; machine=$word;;
      esac;;
    esac
    if [[ -z $sub && ( $cmd == daemon || $cmd == volume || $cmd == snapshots ) ]]; then sub=$word; fi
  done
  if [[ ${words[CURRENT-1]} == --volume-mode ]]; then compadd -- shared copy; return; fi
  if [[ ${words[CURRENT-1]} == --channel ]]; then compadd -- stable dev; return; fi
  case ${words[CURRENT-1]} in --host|--assets|--path|--name|--volume|--snapshot|--branch|--exclude) return;; esac
  if [[ $cmd == cp && ${words[CURRENT]} != -* ]]; then
    if [[ ${words[CURRENT]} != *:* ]]; then
      candidates=(${(f)"$(command nestlet $host completion machines running 2>/dev/null </dev/null)"})
      if (( $#candidates )); then compadd -S : -- $candidates; fi
      _files
    fi
    return
  fi
  if [[ -z $machine && ${words[CURRENT]} != -* ]]; then
    case $cmd in exec|stop) state=running;; start) state=stopped;; esac
    case $cmd in exec|start|stop|rm|snapshot|fork)
      candidates=(${(f)"$(command nestlet $host completion machines $state 2>/dev/null </dev/null)"});;
    esac
    if (( $#candidates )); then compadd -- $candidates; return; fi
  fi
  case "$cmd:$sub" in
@CASES@    *) candidates=(--help);;
  esac
  compadd -- $candidates
}
compdef _nestlet_complete nestlet
"#;

const FISH: &str = r#"function __nestlet_candidates
  set -l args (commandline -opc)
  set -e args[1]
  set -l cmd ''
  set -l sub ''
  set -l machine ''
  set -l host
  set -l skip 0
  set -l prev ''
  for word in $args
    set prev $word
    if test $skip -eq 1
      if test -z "$cmd"
        set host --host $word
      end
      set skip 0
      continue
    end
    if test -z "$cmd"
      if test "$word" = --host
        set skip 1
        continue
      end
      if string match -q -- '--host=*' "$word"
        set host $word
        continue
      end
      set cmd $word
      continue
    end
    if test "$word" = --
      return
    end
    if contains -- "$cmd" run exec start stop rm snapshot fork
      switch $word
        case --name --volume --snapshot --volume-mode
          set skip 1
        case '-*'
        case '*'
          if contains -- "$cmd" run exec
            return
          end
          set machine $word
      end
    end
    if test -z "$sub"; and contains -- "$cmd" daemon volume snapshots
      set sub $word
    end
  end
  if test "$prev" = --volume-mode
    printf '%s\n' shared copy
    return
  end
  if test "$prev" = --channel
    printf '%s\n' stable dev
    return
  end
  if contains -- "$prev" --host --assets --path --name --volume --snapshot --branch --exclude
    return
  end
  if test "$cmd" = cp; and not string match -q -- '-*' (commandline -ct)
    if not string match -q -- '*:*' (commandline -ct)
      for name in (command nestlet $host completion machines running 2>/dev/null </dev/null)
        printf '%s:\n' $name
      end
      __fish_complete_path (commandline -ct)
    end
    return
  end
  if test -z "$machine"; and not string match -q -- '-*' (commandline -ct)
    set -l state
    switch "$cmd"
      case exec stop
        set state running
      case start
        set state stopped
    end
    if contains -- "$cmd" exec start stop rm snapshot fork
      set -l machines (command nestlet $host completion machines $state 2>/dev/null </dev/null)
      if set -q machines[1]
        printf '%s\n' $machines
        return
      end
    end
  end
  set -l candidates --help
  switch "$cmd:$sub"
@CASES@  end
  printf '%s\n' $candidates
end
complete -c nestlet -f -a '(__nestlet_candidates)'
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn completion_vocabulary_matches_parser() {
        for (context, words) in COMPLETIONS {
            for word in *words {
                let mut argv: Vec<&str> = context.split_whitespace().collect();
                argv.push(word);
                if matches!(
                    *word,
                    "--assets"
                        | "--path"
                        | "--name"
                        | "--volume"
                        | "--snapshot"
                        | "--volume-mode"
                        | "--channel"
                        | "--branch"
                        | "--host"
                        | "--exclude"
                ) {
                    argv.push(match *word {
                        "--volume" => "data:/data",
                        "--volume-mode" => "copy",
                        "--channel" => "dev",
                        _ => "value",
                    });
                }
                if *word != "--help" {
                    match (*context, *word) {
                        ("", "exec") => argv.extend(["machine", "true"]),
                        ("", "cp") => argv.extend(["file", "machine:/file"]),
                        ("cp", _) => argv.extend(["file", "machine:/file"]),
                        ("", "rm" | "start" | "stop") => argv.push("machine"),
                        ("", "snapshot") => argv.extend(["machine", "snap"]),
                        ("", "fork") => argv.push("machine"),
                        ("", "completion") => argv.push("bash"),
                        ("snapshots", "rm") => argv.push("snap"),
                        ("volume", "create" | "open" | "rm") => argv.push("data"),
                        ("volume create", _) => argv.insert(2, "data"),
                        ("run", _) => argv.push("image"),
                        ("exec", _) => argv.extend(["machine", "true"]),
                        ("rm", _) => argv.push("machine"),
                        ("snapshot", _) => {
                            argv.insert(1, "machine");
                            argv.insert(2, "snap");
                        }
                        ("fork", _) => argv.insert(1, "machine"),
                        _ => {}
                    }
                }
                assert!(
                    super::super::args::parse(argv.into_iter().map(OsString::from)).is_ok(),
                    "{context}: {word}"
                );
            }
        }
        for shell in ["bash", "zsh", "fish"] {
            let output = script(shell).unwrap();
            for (_, words) in COMPLETIONS {
                for word in *words {
                    assert!(output.contains(word), "{shell}: missing {word}");
                }
            }
        }
    }

    #[test]
    fn offers_machines_by_state_and_only_words_no_shell_expands() {
        use wire::MachineState::{Destroyed, Running, Stopped};
        let list = [
            ("web", Running),
            ("old.1_a-b", Stopped),
            ("", Running),
            ("$(id)", Running),
            ("my web", Running),
            ("-f", Running),
            ("gone", Destroyed),
        ]
        .map(|(name, state)| wire::Machine {
            name: name.into(),
            machine_id: "1a2b3c".into(),
            state: state as i32,
            ..Default::default()
        });
        let words = |state| -> Vec<_> { list.iter().filter_map(|m| offered(m, state)).collect() };
        assert_eq!(
            words(Some(Running)),
            ["web", "1a2b3c", "1a2b3c", "1a2b3c", "1a2b3c"]
        );
        assert_eq!(words(Some(Stopped)), ["old.1_a-b"]);
        assert_eq!(words(None).len(), 6);
    }
}
