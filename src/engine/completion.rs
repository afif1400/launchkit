//! `completion`: shell completion scripts. The scripts and their help text
//! are the output of cobra v1.10.2's completion generator, Copyright 2013-2023
//! The Cobra Authors, under the Apache License 2.0
//! (https://www.apache.org/licenses/LICENSE-2.0).
//!
//! The scripts ask for each completion by calling the root command
//! `__complete` (or `__completeNoDesc`), which `complete` answers.

use std::ffi::OsString;
use std::io::Write;

/// The shells, in the order the help lists them, with each one's script
/// and help.
const SHELLS: [(&str, &str, &str); 4] = [
    ("bash", BASH, BASH_HELP),
    ("fish", FISH, FISH_HELP),
    ("powershell", POWERSHELL, POWERSHELL_HELP),
    ("zsh", ZSH, ZSH_HELP),
];

pub fn run(args: &[OsString], out: &mut dyn Write) -> Result<u8, super::CommandError> {
    let shell = super::subcommand(args).and_then(|name| {
        SHELLS
            .iter()
            .find(|(shell, ..)| *shell == name)
            .map(|s| (name, s))
    });
    let Some((name, (_, script, help))) = shell else {
        // The parent command only groups the shells, so anything else,
        // arguments included, prints its help.
        super::parse_args(args, &[])?;
        return super::write_out(out, HELP);
    };
    let rest = super::without_first(args, name);
    let parsed = super::parse_args(&rest, &["no-descriptions"])?;
    if parsed.help {
        return super::write_out(out, help);
    }
    parsed.no_args(&format!("preflight completion {name}"))?;
    let request = if parsed.flag("no-descriptions") {
        "__completeNoDesc "
    } else {
        "__complete "
    };
    super::write_out(out, &script.replacen("__complete ", request, 1))
}

struct Flag {
    long: &'static str,
    short: Option<char>,
    usage: &'static str,
    value: Value,
}

#[derive(PartialEq)]
enum Value {
    None,
    Text,
    /// Check IDs; the flag may be given more than once.
    CheckIds,
}

/// What a command's positional arguments complete to.
enum Args {
    Files,
    Nothing,
    Commands(&'static [Command]),
}

struct Command {
    name: &'static str,
    short: &'static str,
    /// Sorted by long name, the order the answer lists them in.
    flags: &'static [Flag],
    args: Args,
}

const fn bool_flag(long: &'static str, short: Option<char>, usage: &'static str) -> Flag {
    Flag {
        long,
        short,
        usage,
        value: Value::None,
    }
}

const fn help(usage: &'static str) -> Flag {
    bool_flag("help", Some('h'), usage)
}

const NO_DESCRIPTIONS: Flag = bool_flag("no-descriptions", None, "disable completion descriptions");

const ROOT: Command = Command {
    name: "launchkit",
    short: "",
    flags: &[
        help("help for launchkit"),
        bool_flag("version", Some('V'), "version for launchkit"),
    ],
    args: Args::Commands(&[
        Command {
            name: "checks",
            short: "List all available check and service IDs that can be ignored",
            flags: &[help("help for checks")],
            args: Args::Files,
        },
        Command {
            name: "completion",
            short: "Generate the autocompletion script for the specified shell",
            flags: &[help("help for completion")],
            args: Args::Commands(&[
                Command {
                    name: "bash",
                    short: "Generate the autocompletion script for bash",
                    flags: &[help("help for bash"), NO_DESCRIPTIONS],
                    args: Args::Nothing,
                },
                Command {
                    name: "fish",
                    short: "Generate the autocompletion script for fish",
                    flags: &[help("help for fish"), NO_DESCRIPTIONS],
                    args: Args::Nothing,
                },
                Command {
                    name: "powershell",
                    short: "Generate the autocompletion script for powershell",
                    flags: &[help("help for powershell"), NO_DESCRIPTIONS],
                    args: Args::Nothing,
                },
                Command {
                    name: "zsh",
                    short: "Generate the autocompletion script for zsh",
                    flags: &[help("help for zsh"), NO_DESCRIPTIONS],
                    args: Args::Nothing,
                },
            ]),
        },
        Command {
            name: "ignore",
            short: "Add a check to the ignore list",
            flags: &[help("help for ignore")],
            args: Args::Files,
        },
        Command {
            name: "init",
            short: "Initialize preflight configuration for your project",
            flags: &[
                bool_flag("force", None, "Overwrite an existing preflight.yml"),
                help("help for init"),
                bool_flag(
                    "yes",
                    None,
                    "Accept every detected default without asking (for scripts and CI)",
                ),
            ],
            args: Args::Files,
        },
        Command {
            name: "review",
            short: "Save a local HTML and JSON report",
            flags: &[],
            args: Args::Files,
        },
        Command {
            name: "runs",
            short: "List local reports, newest first",
            flags: &[],
            args: Args::Files,
        },
        Command {
            name: "scan",
            short: "Scan your project for launch readiness",
            flags: &[
                bool_flag("ci", None, "Run in CI mode (no interactivity)"),
                Flag {
                    long: "format",
                    short: None,
                    usage: "Output format: human or json",
                    value: Value::Text,
                },
                help("help for scan"),
                Flag {
                    long: "only",
                    short: None,
                    usage:
                        "Run only these check/service IDs (comma-separated; see 'preflight checks')",
                    value: Value::CheckIds,
                },
                Flag {
                    long: "skip",
                    short: None,
                    usage: "Skip these check/service IDs for this run (comma-separated)",
                    value: Value::CheckIds,
                },
                bool_flag(
                    "verbose",
                    Some('v'),
                    "Show detailed information about each check",
                ),
            ],
            args: Args::Files,
        },
        Command {
            name: "skill",
            short: "Install the project agent skill",
            flags: &[],
            args: Args::Nothing,
        },
        Command {
            name: "unignore",
            short: "Remove a check from the ignore list",
            flags: &[help("help for unignore")],
            args: Args::Files,
        },
    ]),
};

/// Lets the shell complete file names as well.
const DEFAULT: u8 = 0;
/// Offers only the listed candidates.
const NO_FILE: u8 = 4;

/// `__complete <words>... <partial word>`: one candidate per line, with a
/// tab before its description, then the directive line `:<n>` that the
/// scripts read.
pub fn complete(
    args: &[OsString],
    descriptions: bool,
    out: &mut dyn Write,
) -> Result<u8, super::CommandError> {
    let words: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
    let (partial, words) = match words.split_last() {
        Some((last, rest)) => (last.as_ref(), rest),
        None => ("", &[][..]),
    };
    let mut lines = Vec::new();
    let directive = candidates(words.iter().map(|w| w.as_ref()), partial, &mut lines);
    let mut text = String::new();
    for (name, about) in lines {
        text.push_str(&name);
        if descriptions && !about.is_empty() {
            text.push('\t');
            text.push_str(about);
        }
        text.push('\n');
    }
    text.push_str(&format!(":{directive}\n"));
    super::write_out(out, &text)
}

fn candidates<'a>(
    words: impl Iterator<Item = &'a str>,
    partial: &str,
    lines: &mut Vec<(String, &'static str)>,
) -> u8 {
    let mut command = &ROOT;
    let mut given = Vec::new();
    let mut awaiting = None;
    let mut flags_ended = false;
    for word in words {
        let flag_word = !flags_ended && word.len() > 1 && word.starts_with('-');
        if awaiting.take().is_some() {
        } else if flag_word && word == "--" {
            flags_ended = true;
        } else if let (true, Some(long)) = (flag_word, word.strip_prefix("--")) {
            let name = long.split('=').next().unwrap_or_default();
            if let Some(flag) = command.flags.iter().find(|f| f.long == name) {
                given.push(flag.long);
                if flag.value != Value::None && !long.contains('=') {
                    awaiting = Some(flag);
                }
            }
        } else if flag_word {
            for c in word[1..].chars() {
                if let Some(flag) = command.flags.iter().find(|f| f.short == Some(c)) {
                    given.push(flag.long);
                }
            }
        } else if let Args::Commands(subcommands) = command.args {
            let Some(found) = subcommands.iter().find(|c| c.name == word) else {
                return DEFAULT;
            };
            command = found;
            given.clear();
            flags_ended = false;
        }
    }
    let value = |flag: &Flag, lines: &mut Vec<_>| {
        if flag.value != Value::CheckIds {
            return DEFAULT;
        }
        let checks = super::catalog::CHECKS.iter().map(|c| c.id);
        let services = super::catalog::SERVICES.iter().map(|s| s.0);
        let ids = checks
            .chain(services)
            .filter(|&id| super::catalog::canonical(id) == id);
        lines.extend(ids.map(|id| (id.to_owned(), "")));
        NO_FILE
    };
    if let Some(flag) = awaiting {
        return value(flag, lines);
    }
    if !flags_ended {
        if let Some((name, _)) = partial.strip_prefix("--").and_then(|p| p.split_once('=')) {
            return match command.flags.iter().find(|f| f.long == name) {
                Some(flag) => value(flag, lines),
                None => DEFAULT,
            };
        }
        if partial.starts_with('-') {
            for flag in command.flags {
                if given.contains(&flag.long) && flag.value != Value::CheckIds {
                    continue;
                }
                let names = std::iter::once(format!("--{}", flag.long))
                    .chain(flag.short.map(|c| format!("-{c}")));
                for name in names.filter(|n| n.starts_with(partial)) {
                    lines.push((name, flag.usage));
                }
            }
            return NO_FILE;
        }
    }
    match command.args {
        Args::Files => DEFAULT,
        Args::Nothing => NO_FILE,
        Args::Commands(subcommands) => {
            for c in subcommands.iter().filter(|c| c.name.starts_with(partial)) {
                lines.push((c.name.to_owned(), c.short));
            }
            NO_FILE
        }
    }
}

const HELP: &str = r#"Generate the autocompletion script for preflight for the specified shell.
See each sub-command's help for details on how to use the generated script.

Usage:
  preflight completion [command]

Available Commands:
  bash        Generate the autocompletion script for bash
  fish        Generate the autocompletion script for fish
  powershell  Generate the autocompletion script for powershell
  zsh         Generate the autocompletion script for zsh

Flags:
  -h, --help   help for completion

Use "preflight completion [command] --help" for more information about a command.
"#;

const BASH_HELP: &str = r#"Generate the autocompletion script for the bash shell.

This script depends on the 'bash-completion' package.
If it is not installed already, you can install it via your OS's package manager.

To load completions in your current shell session:

	source <(preflight completion bash)

To load completions for every new session, execute once:

#### Linux:

	preflight completion bash > /etc/bash_completion.d/preflight

#### macOS:

	preflight completion bash > $(brew --prefix)/etc/bash_completion.d/preflight

You will need to start a new shell for this setup to take effect.

Usage:
  preflight completion bash

Flags:
  -h, --help              help for bash
      --no-descriptions   disable completion descriptions
"#;

const ZSH_HELP: &str = r#"Generate the autocompletion script for the zsh shell.

If shell completion is not already enabled in your environment you will need
to enable it.  You can execute the following once:

	echo "autoload -U compinit; compinit" >> ~/.zshrc

To load completions in your current shell session:

	source <(preflight completion zsh)

To load completions for every new session, execute once:

#### Linux:

	preflight completion zsh > "${fpath[1]}/_preflight"

#### macOS:

	preflight completion zsh > $(brew --prefix)/share/zsh/site-functions/_preflight

You will need to start a new shell for this setup to take effect.

Usage:
  preflight completion zsh [flags]

Flags:
  -h, --help              help for zsh
      --no-descriptions   disable completion descriptions
"#;

const FISH_HELP: &str = r#"Generate the autocompletion script for the fish shell.

To load completions in your current shell session:

	preflight completion fish | source

To load completions for every new session, execute once:

	preflight completion fish > ~/.config/fish/completions/preflight.fish

You will need to start a new shell for this setup to take effect.

Usage:
  preflight completion fish [flags]

Flags:
  -h, --help              help for fish
      --no-descriptions   disable completion descriptions
"#;

const POWERSHELL_HELP: &str = r#"Generate the autocompletion script for powershell.

To load completions in your current shell session:

	preflight completion powershell | Out-String | Invoke-Expression

To load completions for every new session, add the output of the above command
to your powershell profile.

Usage:
  preflight completion powershell [flags]

Flags:
  -h, --help              help for powershell
      --no-descriptions   disable completion descriptions
"#;

const BASH: &str = r#"# bash completion V2 for preflight                            -*- shell-script -*-

__preflight_debug()
{
    if [[ -n ${BASH_COMP_DEBUG_FILE-} ]]; then
        echo "$*" >> "${BASH_COMP_DEBUG_FILE}"
    fi
}

# Macs have bash3 for which the bash-completion package doesn't include
# _init_completion. This is a minimal version of that function.
__preflight_init_completion()
{
    COMPREPLY=()
    _get_comp_words_by_ref "$@" cur prev words cword
}

# This function calls the preflight program to obtain the completion
# results and the directive.  It fills the 'out' and 'directive' vars.
__preflight_get_completion_results() {
    local requestComp lastParam lastChar args

    # Prepare the command to request completions for the program.
    # Calling ${words[0]} instead of directly preflight allows handling aliases
    args=("${words[@]:1}")
    requestComp="${words[0]} __complete ${args[*]}"

    lastParam=${words[$((${#words[@]}-1))]}
    lastChar=${lastParam:$((${#lastParam}-1)):1}
    __preflight_debug "lastParam ${lastParam}, lastChar ${lastChar}"

    if [[ -z ${cur} && ${lastChar} != = ]]; then
        # If the last parameter is complete (there is a space following it)
        # We add an extra empty parameter so we can indicate this to the go method.
        __preflight_debug "Adding extra empty parameter"
        requestComp="${requestComp} ''"
    fi

    # When completing a flag with an = (e.g., preflight -n=<TAB>)
    # bash focuses on the part after the =, so we need to remove
    # the flag part from $cur
    if [[ ${cur} == -*=* ]]; then
        cur="${cur#*=}"
    fi

    __preflight_debug "Calling ${requestComp}"
    # Use eval to handle any environment variables and such
    out=$(eval "${requestComp}" 2>/dev/null)

    # Extract the directive integer at the very end of the output following a colon (:)
    directive=${out##*:}
    # Remove the directive
    out=${out%:*}
    if [[ ${directive} == "${out}" ]]; then
        # There is not directive specified
        directive=0
    fi
    __preflight_debug "The completion directive is: ${directive}"
    __preflight_debug "The completions are: ${out}"
}

__preflight_process_completion_results() {
    local shellCompDirectiveError=1
    local shellCompDirectiveNoSpace=2
    local shellCompDirectiveNoFileComp=4
    local shellCompDirectiveFilterFileExt=8
    local shellCompDirectiveFilterDirs=16
    local shellCompDirectiveKeepOrder=32

    if (((directive & shellCompDirectiveError) != 0)); then
        # Error code.  No completion.
        __preflight_debug "Received error from custom completion go code"
        return
    else
        if (((directive & shellCompDirectiveNoSpace) != 0)); then
            if [[ $(type -t compopt) == builtin ]]; then
                __preflight_debug "Activating no space"
                compopt -o nospace
            else
                __preflight_debug "No space directive not supported in this version of bash"
            fi
        fi
        if (((directive & shellCompDirectiveKeepOrder) != 0)); then
            if [[ $(type -t compopt) == builtin ]]; then
                # no sort isn't supported for bash less than < 4.4
                if [[ ${BASH_VERSINFO[0]} -lt 4 || ( ${BASH_VERSINFO[0]} -eq 4 && ${BASH_VERSINFO[1]} -lt 4 ) ]]; then
                    __preflight_debug "No sort directive not supported in this version of bash"
                else
                    __preflight_debug "Activating keep order"
                    compopt -o nosort
                fi
            else
                __preflight_debug "No sort directive not supported in this version of bash"
            fi
        fi
        if (((directive & shellCompDirectiveNoFileComp) != 0)); then
            if [[ $(type -t compopt) == builtin ]]; then
                __preflight_debug "Activating no file completion"
                compopt +o default
            else
                __preflight_debug "No file completion directive not supported in this version of bash"
            fi
        fi
    fi

    # Separate activeHelp from normal completions
    local completions=()
    local activeHelp=()
    __preflight_extract_activeHelp

    if (((directive & shellCompDirectiveFilterFileExt) != 0)); then
        # File extension filtering
        local fullFilter="" filter filteringCmd

        # Do not use quotes around the $completions variable or else newline
        # characters will be kept.
        for filter in ${completions[*]}; do
            fullFilter+="$filter|"
        done

        filteringCmd="_filedir $fullFilter"
        __preflight_debug "File filtering command: $filteringCmd"
        $filteringCmd
    elif (((directive & shellCompDirectiveFilterDirs) != 0)); then
        # File completion for directories only

        local subdir
        subdir=${completions[0]}
        if [[ -n $subdir ]]; then
            __preflight_debug "Listing directories in $subdir"
            pushd "$subdir" >/dev/null 2>&1 && _filedir -d && popd >/dev/null 2>&1 || return
        else
            __preflight_debug "Listing directories in ."
            _filedir -d
        fi
    else
        __preflight_handle_completion_types
    fi

    __preflight_handle_special_char "$cur" :
    __preflight_handle_special_char "$cur" =

    # Print the activeHelp statements before we finish
    __preflight_handle_activeHelp
}

__preflight_handle_activeHelp() {
    # Print the activeHelp statements
    if ((${#activeHelp[*]} != 0)); then
        if [ -z $COMP_TYPE ]; then
            # Bash v3 does not set the COMP_TYPE variable.
            printf "\n";
            printf "%s\n" "${activeHelp[@]}"
            printf "\n"
            __preflight_reprint_commandLine
            return
        fi

        # Only print ActiveHelp on the second TAB press
        if [ $COMP_TYPE -eq 63 ]; then
            printf "\n"
            printf "%s\n" "${activeHelp[@]}"

            if ((${#COMPREPLY[*]} == 0)); then
                # When there are no completion choices from the program, file completion
                # may kick in if the program has not disabled it; in such a case, we want
                # to know if any files will match what the user typed, so that we know if
                # there will be completions presented, so that we know how to handle ActiveHelp.
                # To find out, we actually trigger the file completion ourselves;
                # the call to _filedir will fill COMPREPLY if files match.
                if (((directive & shellCompDirectiveNoFileComp) == 0)); then
                    __preflight_debug "Listing files"
                    _filedir
                fi
            fi

            if ((${#COMPREPLY[*]} != 0)); then
                # If there are completion choices to be shown, print a delimiter.
                # Re-printing the command-line will automatically be done
                # by the shell when it prints the completion choices.
                printf -- "--"
            else
                # When there are no completion choices at all, we need
                # to re-print the command-line since the shell will
                # not be doing it itself.
                __preflight_reprint_commandLine
            fi
        elif [ $COMP_TYPE -eq 37 ] || [ $COMP_TYPE -eq 42 ]; then
            # For completion type: menu-complete/menu-complete-backward and insert-completions
            # the completions are immediately inserted into the command-line, so we first
            # print the activeHelp message and reprint the command-line since the shell won't.
            printf "\n"
            printf "%s\n" "${activeHelp[@]}"

            __preflight_reprint_commandLine
        fi
    fi
}

__preflight_reprint_commandLine() {
    # The prompt format is only available from bash 4.4.
    # We test if it is available before using it.
    if (x=${PS1@P}) 2> /dev/null; then
        printf "%s" "${PS1@P}${COMP_LINE[@]}"
    else
        # Can't print the prompt.  Just print the
        # text the user had typed, it is workable enough.
        printf "%s" "${COMP_LINE[@]}"
    fi
}

# Separate activeHelp lines from real completions.
# Fills the $activeHelp and $completions arrays.
__preflight_extract_activeHelp() {
    local activeHelpMarker="_activeHelp_ "
    local endIndex=${#activeHelpMarker}

    while IFS='' read -r comp; do
        [[ -z $comp ]] && continue

        if [[ ${comp:0:endIndex} == $activeHelpMarker ]]; then
            comp=${comp:endIndex}
            __preflight_debug "ActiveHelp found: $comp"
            if [[ -n $comp ]]; then
                activeHelp+=("$comp")
            fi
        else
            # Not an activeHelp line but a normal completion
            completions+=("$comp")
        fi
    done <<<"${out}"
}

__preflight_handle_completion_types() {
    __preflight_debug "__preflight_handle_completion_types: COMP_TYPE is $COMP_TYPE"

    case $COMP_TYPE in
    37|42)
        # Type: menu-complete/menu-complete-backward and insert-completions
        # If the user requested inserting one completion at a time, or all
        # completions at once on the command-line we must remove the descriptions.
        # https://github.com/spf13/cobra/issues/1508

        # If there are no completions, we don't need to do anything
        (( ${#completions[@]} == 0 )) && return 0

        local tab=$'\t'

        # Strip any description and escape the completion to handled special characters
        IFS=$'\n' read -ra completions -d '' < <(printf "%q\n" "${completions[@]%%$tab*}")

        # Only consider the completions that match
        IFS=$'\n' read -ra COMPREPLY -d '' < <(IFS=$'\n'; compgen -W "${completions[*]}" -- "${cur}")

        # compgen looses the escaping so we need to escape all completions again since they will
        # all be inserted on the command-line.
        IFS=$'\n' read -ra COMPREPLY -d '' < <(printf "%q\n" "${COMPREPLY[@]}")
        ;;

    *)
        # Type: complete (normal completion)
        __preflight_handle_standard_completion_case
        ;;
    esac
}

__preflight_handle_standard_completion_case() {
    local tab=$'\t'

    # If there are no completions, we don't need to do anything
    (( ${#completions[@]} == 0 )) && return 0

    # Short circuit to optimize if we don't have descriptions
    if [[ "${completions[*]}" != *$tab* ]]; then
        # First, escape the completions to handle special characters
        IFS=$'\n' read -ra completions -d '' < <(printf "%q\n" "${completions[@]}")
        # Only consider the completions that match what the user typed
        IFS=$'\n' read -ra COMPREPLY -d '' < <(IFS=$'\n'; compgen -W "${completions[*]}" -- "${cur}")

        # compgen looses the escaping so, if there is only a single completion, we need to
        # escape it again because it will be inserted on the command-line.  If there are multiple
        # completions, we don't want to escape them because they will be printed in a list
        # and we don't want to show escape characters in that list.
        if (( ${#COMPREPLY[@]} == 1 )); then
            COMPREPLY[0]=$(printf "%q" "${COMPREPLY[0]}")
        fi
        return 0
    fi

    local longest=0
    local compline
    # Look for the longest completion so that we can format things nicely
    while IFS='' read -r compline; do
        [[ -z $compline ]] && continue

        # Before checking if the completion matches what the user typed,
        # we need to strip any description and escape the completion to handle special
        # characters because those escape characters are part of what the user typed.
        # Don't call "printf" in a sub-shell because it will be much slower
        # since we are in a loop.
        printf -v comp "%q" "${compline%%$tab*}" &>/dev/null || comp=$(printf "%q" "${compline%%$tab*}")

        # Only consider the completions that match
        [[ $comp == "$cur"* ]] || continue

        # The completions matches.  Add it to the list of full completions including
        # its description.  We don't escape the completion because it may get printed
        # in a list if there are more than one and we don't want show escape characters
        # in that list.
        COMPREPLY+=("$compline")

        # Strip any description before checking the length, and again, don't escape
        # the completion because this length is only used when printing the completions
        # in a list and we don't want show escape characters in that list.
        comp=${compline%%$tab*}
        if ((${#comp}>longest)); then
            longest=${#comp}
        fi
    done < <(printf "%s\n" "${completions[@]}")

    # If there is a single completion left, remove the description text and escape any special characters
    if ((${#COMPREPLY[*]} == 1)); then
        __preflight_debug "COMPREPLY[0]: ${COMPREPLY[0]}"
        COMPREPLY[0]=$(printf "%q" "${COMPREPLY[0]%%$tab*}")
        __preflight_debug "Removed description from single completion, which is now: ${COMPREPLY[0]}"
    else
        # Format the descriptions
        __preflight_format_comp_descriptions $longest
    fi
}

__preflight_handle_special_char()
{
    local comp="$1"
    local char=$2
    if [[ "$comp" == *${char}* && "$COMP_WORDBREAKS" == *${char}* ]]; then
        local word=${comp%"${comp##*${char}}"}
        local idx=${#COMPREPLY[*]}
        while ((--idx >= 0)); do
            COMPREPLY[idx]=${COMPREPLY[idx]#"$word"}
        done
    fi
}

__preflight_format_comp_descriptions()
{
    local tab=$'\t'
    local comp desc maxdesclength
    local longest=$1

    local i ci
    for ci in ${!COMPREPLY[*]}; do
        comp=${COMPREPLY[ci]}
        # Properly format the description string which follows a tab character if there is one
        if [[ "$comp" == *$tab* ]]; then
            __preflight_debug "Original comp: $comp"
            desc=${comp#*$tab}
            comp=${comp%%$tab*}

            # $COLUMNS stores the current shell width.
            # Remove an extra 4 because we add 2 spaces and 2 parentheses.
            maxdesclength=$(( COLUMNS - longest - 4 ))

            # Make sure we can fit a description of at least 8 characters
            # if we are to align the descriptions.
            if ((maxdesclength > 8)); then
                # Add the proper number of spaces to align the descriptions
                for ((i = ${#comp} ; i < longest ; i++)); do
                    comp+=" "
                done
            else
                # Don't pad the descriptions so we can fit more text after the completion
                maxdesclength=$(( COLUMNS - ${#comp} - 4 ))
            fi

            # If there is enough space for any description text,
            # truncate the descriptions that are too long for the shell width
            if ((maxdesclength > 0)); then
                if ((${#desc} > maxdesclength)); then
                    desc=${desc:0:$(( maxdesclength - 1 ))}
                    desc+="…"
                fi
                comp+="  ($desc)"
            fi
            COMPREPLY[ci]=$comp
            __preflight_debug "Final comp: $comp"
        fi
    done
}

__start_preflight()
{
    local cur prev words cword split

    COMPREPLY=()

    # Call _init_completion from the bash-completion package
    # to prepare the arguments properly
    if declare -F _init_completion >/dev/null 2>&1; then
        _init_completion -n =: || return
    else
        __preflight_init_completion -n =: || return
    fi

    __preflight_debug
    __preflight_debug "========= starting completion logic =========="
    __preflight_debug "cur is ${cur}, words[*] is ${words[*]}, #words[@] is ${#words[@]}, cword is $cword"

    # The user could have moved the cursor backwards on the command-line.
    # We need to trigger completion from the $cword location, so we need
    # to truncate the command-line ($words) up to the $cword location.
    words=("${words[@]:0:$cword+1}")
    __preflight_debug "Truncated words[*]: ${words[*]},"

    local out directive
    __preflight_get_completion_results
    __preflight_process_completion_results
}

if [[ $(type -t compopt) = "builtin" ]]; then
    complete -o default -F __start_preflight preflight
else
    complete -o default -o nospace -F __start_preflight preflight
fi

# ex: ts=4 sw=4 et filetype=sh
"#;

const ZSH: &str = r#"#compdef preflight
compdef _preflight preflight

# zsh completion for preflight                            -*- shell-script -*-

__preflight_debug()
{
    local file="$BASH_COMP_DEBUG_FILE"
    if [[ -n ${file} ]]; then
        echo "$*" >> "${file}"
    fi
}

_preflight()
{
    local shellCompDirectiveError=1
    local shellCompDirectiveNoSpace=2
    local shellCompDirectiveNoFileComp=4
    local shellCompDirectiveFilterFileExt=8
    local shellCompDirectiveFilterDirs=16
    local shellCompDirectiveKeepOrder=32

    local lastParam lastChar flagPrefix requestComp out directive comp lastComp noSpace keepOrder
    local -a completions

    __preflight_debug "\n========= starting completion logic =========="
    __preflight_debug "CURRENT: ${CURRENT}, words[*]: ${words[*]}"

    # The user could have moved the cursor backwards on the command-line.
    # We need to trigger completion from the $CURRENT location, so we need
    # to truncate the command-line ($words) up to the $CURRENT location.
    # (We cannot use $CURSOR as its value does not work when a command is an alias.)
    words=("${=words[1,CURRENT]}")
    __preflight_debug "Truncated words[*]: ${words[*]},"

    lastParam=${words[-1]}
    lastChar=${lastParam[-1]}
    __preflight_debug "lastParam: ${lastParam}, lastChar: ${lastChar}"

    # For zsh, when completing a flag with an = (e.g., preflight -n=<TAB>)
    # completions must be prefixed with the flag
    setopt local_options BASH_REMATCH
    if [[ "${lastParam}" =~ '-.*=' ]]; then
        # We are dealing with a flag with an =
        flagPrefix="-P ${BASH_REMATCH}"
    fi

    # Prepare the command to obtain completions
    requestComp="${words[1]} __complete ${words[2,-1]}"
    if [ "${lastChar}" = "" ]; then
        # If the last parameter is complete (there is a space following it)
        # We add an extra empty parameter so we can indicate this to the go completion code.
        __preflight_debug "Adding extra empty parameter"
        requestComp="${requestComp} \"\""
    fi

    __preflight_debug "About to call: eval ${requestComp}"

    # Use eval to handle any environment variables and such
    out=$(eval ${requestComp} 2>/dev/null)
    __preflight_debug "completion output: ${out}"

    # Extract the directive integer following a : from the last line
    local lastLine
    while IFS='\n' read -r line; do
        lastLine=${line}
    done < <(printf "%s\n" "${out[@]}")
    __preflight_debug "last line: ${lastLine}"

    if [ "${lastLine[1]}" = : ]; then
        directive=${lastLine[2,-1]}
        # Remove the directive including the : and the newline
        local suffix
        (( suffix=${#lastLine}+2))
        out=${out[1,-$suffix]}
    else
        # There is no directive specified.  Leave $out as is.
        __preflight_debug "No directive found.  Setting do default"
        directive=0
    fi

    __preflight_debug "directive: ${directive}"
    __preflight_debug "completions: ${out}"
    __preflight_debug "flagPrefix: ${flagPrefix}"

    if [ $((directive & shellCompDirectiveError)) -ne 0 ]; then
        __preflight_debug "Completion received error. Ignoring completions."
        return
    fi

    local activeHelpMarker="_activeHelp_ "
    local endIndex=${#activeHelpMarker}
    local startIndex=$((${#activeHelpMarker}+1))
    local hasActiveHelp=0
    while IFS='\n' read -r comp; do
        # Check if this is an activeHelp statement (i.e., prefixed with $activeHelpMarker)
        if [ "${comp[1,$endIndex]}" = "$activeHelpMarker" ];then
            __preflight_debug "ActiveHelp found: $comp"
            comp="${comp[$startIndex,-1]}"
            if [ -n "$comp" ]; then
                compadd -x "${comp}"
                __preflight_debug "ActiveHelp will need delimiter"
                hasActiveHelp=1
            fi

            continue
        fi

        if [ -n "$comp" ]; then
            # If requested, completions are returned with a description.
            # The description is preceded by a TAB character.
            # For zsh's _describe, we need to use a : instead of a TAB.
            # We first need to escape any : as part of the completion itself.
            comp=${comp//:/\\:}

            local tab="$(printf '\t')"
            comp=${comp//$tab/:}

            __preflight_debug "Adding completion: ${comp}"
            completions+=${comp}
            lastComp=$comp
        fi
    done < <(printf "%s\n" "${out[@]}")

    # Add a delimiter after the activeHelp statements, but only if:
    # - there are completions following the activeHelp statements, or
    # - file completion will be performed (so there will be choices after the activeHelp)
    if [ $hasActiveHelp -eq 1 ]; then
        if [ ${#completions} -ne 0 ] || [ $((directive & shellCompDirectiveNoFileComp)) -eq 0 ]; then
            __preflight_debug "Adding activeHelp delimiter"
            compadd -x "--"
            hasActiveHelp=0
        fi
    fi

    if [ $((directive & shellCompDirectiveNoSpace)) -ne 0 ]; then
        __preflight_debug "Activating nospace."
        noSpace="-S ''"
    fi

    if [ $((directive & shellCompDirectiveKeepOrder)) -ne 0 ]; then
        __preflight_debug "Activating keep order."
        keepOrder="-V"
    fi

    if [ $((directive & shellCompDirectiveFilterFileExt)) -ne 0 ]; then
        # File extension filtering
        local filteringCmd
        filteringCmd='_files'
        for filter in ${completions[@]}; do
            if [ ${filter[1]} != '*' ]; then
                # zsh requires a glob pattern to do file filtering
                filter="\*.$filter"
            fi
            filteringCmd+=" -g $filter"
        done
        filteringCmd+=" ${flagPrefix}"

        __preflight_debug "File filtering command: $filteringCmd"
        _arguments '*:filename:'"$filteringCmd"
    elif [ $((directive & shellCompDirectiveFilterDirs)) -ne 0 ]; then
        # File completion for directories only
        local subdir
        subdir="${completions[1]}"
        if [ -n "$subdir" ]; then
            __preflight_debug "Listing directories in $subdir"
            pushd "${subdir}" >/dev/null 2>&1
        else
            __preflight_debug "Listing directories in ."
        fi

        local result
        _arguments '*:dirname:_files -/'" ${flagPrefix}"
        result=$?
        if [ -n "$subdir" ]; then
            popd >/dev/null 2>&1
        fi
        return $result
    else
        __preflight_debug "Calling _describe"
        if eval _describe $keepOrder "completions" completions $flagPrefix $noSpace; then
            __preflight_debug "_describe found some completions"

            # Return the success of having called _describe
            return 0
        else
            __preflight_debug "_describe did not find completions."
            __preflight_debug "Checking if we should do file completion."
            if [ $((directive & shellCompDirectiveNoFileComp)) -ne 0 ]; then
                __preflight_debug "deactivating file completion"

                # We must return an error code here to let zsh know that there were no
                # completions found by _describe; this is what will trigger other
                # matching algorithms to attempt to find completions.
                # For example zsh can match letters in the middle of words.
                return 1
            else
                # Perform file completion
                __preflight_debug "Activating file completion"

                # We must return the result of this command, so it must be the
                # last command, or else we must store its result to return it.
                _arguments '*:filename:_files'" ${flagPrefix}"
            fi
        fi
    fi
}

# don't run the completion function when being source-ed or eval-ed
if [ "$funcstack[1]" = "_preflight" ]; then
    _preflight
fi
"#;

const FISH: &str = r#"# fish completion for preflight                            -*- shell-script -*-

function __preflight_debug
    set -l file "$BASH_COMP_DEBUG_FILE"
    if test -n "$file"
        echo "$argv" >> $file
    end
end

function __preflight_perform_completion
    __preflight_debug "Starting __preflight_perform_completion"

    # Extract all args except the last one
    set -l args (commandline -opc)
    # Extract the last arg and escape it in case it is a space
    set -l lastArg (string escape -- (commandline -ct))

    __preflight_debug "args: $args"
    __preflight_debug "last arg: $lastArg"

    # Disable ActiveHelp which is not supported for fish shell
    set -l requestComp "PREFLIGHT_ACTIVE_HELP=0 $args[1] __complete $args[2..-1] $lastArg"

    __preflight_debug "Calling $requestComp"
    set -l results (eval $requestComp 2> /dev/null)

    # Some programs may output extra empty lines after the directive.
    # Let's ignore them or else it will break completion.
    # Ref: https://github.com/spf13/cobra/issues/1279
    for line in $results[-1..1]
        if test (string trim -- $line) = ""
            # Found an empty line, remove it
            set results $results[1..-2]
        else
            # Found non-empty line, we have our proper output
            break
        end
    end

    set -l comps $results[1..-2]
    set -l directiveLine $results[-1]

    # For Fish, when completing a flag with an = (e.g., <program> -n=<TAB>)
    # completions must be prefixed with the flag
    set -l flagPrefix (string match -r -- '-.*=' "$lastArg")

    __preflight_debug "Comps: $comps"
    __preflight_debug "DirectiveLine: $directiveLine"
    __preflight_debug "flagPrefix: $flagPrefix"

    for comp in $comps
        printf "%s%s\n" "$flagPrefix" "$comp"
    end

    printf "%s\n" "$directiveLine"
end

# this function limits calls to __preflight_perform_completion, by caching the result behind $__preflight_perform_completion_once_result
function __preflight_perform_completion_once
    __preflight_debug "Starting __preflight_perform_completion_once"

    if test -n "$__preflight_perform_completion_once_result"
        __preflight_debug "Seems like a valid result already exists, skipping __preflight_perform_completion"
        return 0
    end

    set --global __preflight_perform_completion_once_result (__preflight_perform_completion)
    if test -z "$__preflight_perform_completion_once_result"
        __preflight_debug "No completions, probably due to a failure"
        return 1
    end

    __preflight_debug "Performed completions and set __preflight_perform_completion_once_result"
    return 0
end

# this function is used to clear the $__preflight_perform_completion_once_result variable after completions are run
function __preflight_clear_perform_completion_once_result
    __preflight_debug ""
    __preflight_debug "========= clearing previously set __preflight_perform_completion_once_result variable =========="
    set --erase __preflight_perform_completion_once_result
    __preflight_debug "Successfully erased the variable __preflight_perform_completion_once_result"
end

function __preflight_requires_order_preservation
    __preflight_debug ""
    __preflight_debug "========= checking if order preservation is required =========="

    __preflight_perform_completion_once
    if test -z "$__preflight_perform_completion_once_result"
        __preflight_debug "Error determining if order preservation is required"
        return 1
    end

    set -l directive (string sub --start 2 $__preflight_perform_completion_once_result[-1])
    __preflight_debug "Directive is: $directive"

    set -l shellCompDirectiveKeepOrder 32
    set -l keeporder (math (math --scale 0 $directive / $shellCompDirectiveKeepOrder) % 2)
    __preflight_debug "Keeporder is: $keeporder"

    if test $keeporder -ne 0
        __preflight_debug "This does require order preservation"
        return 0
    end

    __preflight_debug "This doesn't require order preservation"
    return 1
end


# This function does two things:
# - Obtain the completions and store them in the global __preflight_comp_results
# - Return false if file completion should be performed
function __preflight_prepare_completions
    __preflight_debug ""
    __preflight_debug "========= starting completion logic =========="

    # Start fresh
    set --erase __preflight_comp_results

    __preflight_perform_completion_once
    __preflight_debug "Completion results: $__preflight_perform_completion_once_result"

    if test -z "$__preflight_perform_completion_once_result"
        __preflight_debug "No completion, probably due to a failure"
        # Might as well do file completion, in case it helps
        return 1
    end

    set -l directive (string sub --start 2 $__preflight_perform_completion_once_result[-1])
    set --global __preflight_comp_results $__preflight_perform_completion_once_result[1..-2]

    __preflight_debug "Completions are: $__preflight_comp_results"
    __preflight_debug "Directive is: $directive"

    set -l shellCompDirectiveError 1
    set -l shellCompDirectiveNoSpace 2
    set -l shellCompDirectiveNoFileComp 4
    set -l shellCompDirectiveFilterFileExt 8
    set -l shellCompDirectiveFilterDirs 16

    if test -z "$directive"
        set directive 0
    end

    set -l compErr (math (math --scale 0 $directive / $shellCompDirectiveError) % 2)
    if test $compErr -eq 1
        __preflight_debug "Received error directive: aborting."
        # Might as well do file completion, in case it helps
        return 1
    end

    set -l filefilter (math (math --scale 0 $directive / $shellCompDirectiveFilterFileExt) % 2)
    set -l dirfilter (math (math --scale 0 $directive / $shellCompDirectiveFilterDirs) % 2)
    if test $filefilter -eq 1; or test $dirfilter -eq 1
        __preflight_debug "File extension filtering or directory filtering not supported"
        # Do full file completion instead
        return 1
    end

    set -l nospace (math (math --scale 0 $directive / $shellCompDirectiveNoSpace) % 2)
    set -l nofiles (math (math --scale 0 $directive / $shellCompDirectiveNoFileComp) % 2)

    __preflight_debug "nospace: $nospace, nofiles: $nofiles"

    # If we want to prevent a space, or if file completion is NOT disabled,
    # we need to count the number of valid completions.
    # To do so, we will filter on prefix as the completions we have received
    # may not already be filtered so as to allow fish to match on different
    # criteria than the prefix.
    if test $nospace -ne 0; or test $nofiles -eq 0
        set -l prefix (commandline -t | string escape --style=regex)
        __preflight_debug "prefix: $prefix"

        set -l completions (string match -r -- "^$prefix.*" $__preflight_comp_results)
        set --global __preflight_comp_results $completions
        __preflight_debug "Filtered completions are: $__preflight_comp_results"

        # Important not to quote the variable for count to work
        set -l numComps (count $__preflight_comp_results)
        __preflight_debug "numComps: $numComps"

        if test $numComps -eq 1; and test $nospace -ne 0
            # We must first split on \t to get rid of the descriptions to be
            # able to check what the actual completion will be.
            # We don't need descriptions anyway since there is only a single
            # real completion which the shell will expand immediately.
            set -l split (string split --max 1 \t $__preflight_comp_results[1])

            # Fish won't add a space if the completion ends with any
            # of the following characters: @=/:.,
            set -l lastChar (string sub -s -1 -- $split)
            if not string match -r -q "[@=/:.,]" -- "$lastChar"
                # In other cases, to support the "nospace" directive we trick the shell
                # by outputting an extra, longer completion.
                __preflight_debug "Adding second completion to perform nospace directive"
                set --global __preflight_comp_results $split[1] $split[1].
                __preflight_debug "Completions are now: $__preflight_comp_results"
            end
        end

        if test $numComps -eq 0; and test $nofiles -eq 0
            # To be consistent with bash and zsh, we only trigger file
            # completion when there are no other completions
            __preflight_debug "Requesting file completion"
            return 1
        end
    end

    return 0
end

# Since Fish completions are only loaded once the user triggers them, we trigger them ourselves
# so we can properly delete any completions provided by another script.
# Only do this if the program can be found, or else fish may print some errors; besides,
# the existing completions will only be loaded if the program can be found.
if type -q "preflight"
    # The space after the program name is essential to trigger completion for the program
    # and not completion of the program name itself.
    # Also, we use '> /dev/null 2>&1' since '&>' is not supported in older versions of fish.
    complete --do-complete "preflight " > /dev/null 2>&1
end

# Remove any pre-existing completions for the program since we will be handling all of them.
complete -c preflight -e

# this will get called after the two calls below and clear the $__preflight_perform_completion_once_result global
complete -c preflight -n '__preflight_clear_perform_completion_once_result'
# The call to __preflight_prepare_completions will setup __preflight_comp_results
# which provides the program's completion choices.
# If this doesn't require order preservation, we don't use the -k flag
complete -c preflight -n 'not __preflight_requires_order_preservation && __preflight_prepare_completions' -f -a '$__preflight_comp_results'
# otherwise we use the -k flag
complete -k -c preflight -n '__preflight_requires_order_preservation && __preflight_prepare_completions' -f -a '$__preflight_comp_results'
"#;

const POWERSHELL: &str = r#"# powershell completion for preflight                            -*- shell-script -*-

function __preflight_debug {
    if ($env:BASH_COMP_DEBUG_FILE) {
        "$args" | Out-File -Append -FilePath "$env:BASH_COMP_DEBUG_FILE"
    }
}

filter __preflight_escapeStringWithSpecialChars {
    $_ -replace '\s|#|@|\$|;|,|''|\{|\}|\(|\)|"|`|\||<|>|&','`$&'
}

[scriptblock]${__preflightCompleterBlock} = {
    param(
            $WordToComplete,
            $CommandAst,
            $CursorPosition
        )

    # Get the current command line and convert into a string
    $Command = $CommandAst.CommandElements
    $Command = "$Command"

    __preflight_debug ""
    __preflight_debug "========= starting completion logic =========="
    __preflight_debug "WordToComplete: $WordToComplete Command: $Command CursorPosition: $CursorPosition"

    # The user could have moved the cursor backwards on the command-line.
    # We need to trigger completion from the $CursorPosition location, so we need
    # to truncate the command-line ($Command) up to the $CursorPosition location.
    # Make sure the $Command is longer then the $CursorPosition before we truncate.
    # This happens because the $Command does not include the last space.
    if ($Command.Length -gt $CursorPosition) {
        $Command=$Command.Substring(0,$CursorPosition)
    }
    __preflight_debug "Truncated command: $Command"

    $ShellCompDirectiveError=1
    $ShellCompDirectiveNoSpace=2
    $ShellCompDirectiveNoFileComp=4
    $ShellCompDirectiveFilterFileExt=8
    $ShellCompDirectiveFilterDirs=16
    $ShellCompDirectiveKeepOrder=32

    # Prepare the command to request completions for the program.
    # Split the command at the first space to separate the program and arguments.
    $Program,$Arguments = $Command.Split(" ",2)

    $RequestComp="$Program __complete $Arguments"
    __preflight_debug "RequestComp: $RequestComp"

    # we cannot use $WordToComplete because it
    # has the wrong values if the cursor was moved
    # so use the last argument
    if ($WordToComplete -ne "" ) {
        $WordToComplete = $Arguments.Split(" ")[-1]
    }
    __preflight_debug "New WordToComplete: $WordToComplete"


    # Check for flag with equal sign
    $IsEqualFlag = ($WordToComplete -Like "--*=*" )
    if ( $IsEqualFlag ) {
        __preflight_debug "Completing equal sign flag"
        # Remove the flag part
        $Flag,$WordToComplete = $WordToComplete.Split("=",2)
    }

    if ( $WordToComplete -eq "" -And ( -Not $IsEqualFlag )) {
        # If the last parameter is complete (there is a space following it)
        # We add an extra empty parameter so we can indicate this to the go method.
        __preflight_debug "Adding extra empty parameter"
        # PowerShell 7.2+ changed the way how the arguments are passed to executables,
        # so for pre-7.2 or when Legacy argument passing is enabled we need to use
        # `"`" to pass an empty argument, a "" or '' does not work!!!
        if ($PSVersionTable.PsVersion -lt [version]'7.2.0' -or
            ($PSVersionTable.PsVersion -lt [version]'7.3.0' -and -not [ExperimentalFeature]::IsEnabled("PSNativeCommandArgumentPassing")) -or
            (($PSVersionTable.PsVersion -ge [version]'7.3.0' -or [ExperimentalFeature]::IsEnabled("PSNativeCommandArgumentPassing")) -and
              $PSNativeCommandArgumentPassing -eq 'Legacy')) {
             $RequestComp="$RequestComp" + ' `"`"'
        } else {
             $RequestComp="$RequestComp" + ' ""'
        }
    }

    __preflight_debug "Calling $RequestComp"
    # First disable ActiveHelp which is not supported for Powershell
    ${env:PREFLIGHT_ACTIVE_HELP}=0

    #call the command store the output in $out and redirect stderr and stdout to null
    # $Out is an array contains each line per element
    Invoke-Expression -OutVariable out "$RequestComp" 2>&1 | Out-Null

    # get directive from last line
    [int]$Directive = $Out[-1].TrimStart(':')
    if ($Directive -eq "") {
        # There is no directive specified
        $Directive = 0
    }
    __preflight_debug "The completion directive is: $Directive"

    # remove directive (last element) from out
    $Out = $Out | Where-Object { $_ -ne $Out[-1] }
    __preflight_debug "The completions are: $Out"

    if (($Directive -band $ShellCompDirectiveError) -ne 0 ) {
        # Error code.  No completion.
        __preflight_debug "Received error from custom completion go code"
        return
    }

    $Longest = 0
    [Array]$Values = $Out | ForEach-Object {
        #Split the output in name and description
        $Name, $Description = $_.Split("`t",2)
        __preflight_debug "Name: $Name Description: $Description"

        # Look for the longest completion so that we can format things nicely
        if ($Longest -lt $Name.Length) {
            $Longest = $Name.Length
        }

        # Set the description to a one space string if there is none set.
        # This is needed because the CompletionResult does not accept an empty string as argument
        if (-Not $Description) {
            $Description = " "
        }
        New-Object -TypeName PSCustomObject -Property @{
            Name = "$Name"
            Description = "$Description"
        }
    }


    $Space = " "
    if (($Directive -band $ShellCompDirectiveNoSpace) -ne 0 ) {
        # remove the space here
        __preflight_debug "ShellCompDirectiveNoSpace is called"
        $Space = ""
    }

    if ((($Directive -band $ShellCompDirectiveFilterFileExt) -ne 0 ) -or
       (($Directive -band $ShellCompDirectiveFilterDirs) -ne 0 ))  {
        __preflight_debug "ShellCompDirectiveFilterFileExt ShellCompDirectiveFilterDirs are not supported"

        # return here to prevent the completion of the extensions
        return
    }

    $Values = $Values | Where-Object {
        # filter the result
        $_.Name -like "$WordToComplete*"

        # Join the flag back if we have an equal sign flag
        if ( $IsEqualFlag ) {
            __preflight_debug "Join the equal sign flag back to the completion value"
            $_.Name = $Flag + "=" + $_.Name
        }
    }

    # we sort the values in ascending order by name if keep order isn't passed
    if (($Directive -band $ShellCompDirectiveKeepOrder) -eq 0 ) {
        $Values = $Values | Sort-Object -Property Name
    }

    if (($Directive -band $ShellCompDirectiveNoFileComp) -ne 0 ) {
        __preflight_debug "ShellCompDirectiveNoFileComp is called"

        if ($Values.Length -eq 0) {
            # Just print an empty string here so the
            # shell does not start to complete paths.
            # We cannot use CompletionResult here because
            # it does not accept an empty string as argument.
            ""
            return
        }
    }

    # Get the current mode
    $Mode = (Get-PSReadLineKeyHandler | Where-Object {$_.Key -eq "Tab" }).Function
    __preflight_debug "Mode: $Mode"

    $Values | ForEach-Object {

        # store temporary because switch will overwrite $_
        $comp = $_

        # PowerShell supports three different completion modes
        # - TabCompleteNext (default windows style - on each key press the next option is displayed)
        # - Complete (works like bash)
        # - MenuComplete (works like zsh)
        # You set the mode with Set-PSReadLineKeyHandler -Key Tab -Function <mode>

        # CompletionResult Arguments:
        # 1) CompletionText text to be used as the auto completion result
        # 2) ListItemText   text to be displayed in the suggestion list
        # 3) ResultType     type of completion result
        # 4) ToolTip        text for the tooltip with details about the object

        switch ($Mode) {

            # bash like
            "Complete" {

                if ($Values.Length -eq 1) {
                    __preflight_debug "Only one completion left"

                    # insert space after value
                    $CompletionText = $($comp.Name | __preflight_escapeStringWithSpecialChars) + $Space
                    if ($ExecutionContext.SessionState.LanguageMode -eq "FullLanguage"){
                        [System.Management.Automation.CompletionResult]::new($CompletionText, "$($comp.Name)", 'ParameterValue', "$($comp.Description)")
                    } else {
                        $CompletionText
                    }

                } else {
                    # Add the proper number of spaces to align the descriptions
                    while($comp.Name.Length -lt $Longest) {
                        $comp.Name = $comp.Name + " "
                    }

                    # Check for empty description and only add parentheses if needed
                    if ($($comp.Description) -eq " " ) {
                        $Description = ""
                    } else {
                        $Description = "  ($($comp.Description))"
                    }

                    $CompletionText = "$($comp.Name)$Description"
                    if ($ExecutionContext.SessionState.LanguageMode -eq "FullLanguage"){
                        [System.Management.Automation.CompletionResult]::new($CompletionText, "$($comp.Name)$Description", 'ParameterValue', "$($comp.Description)")
                    } else {
                        $CompletionText
                    }
                }
             }

            # zsh like
            "MenuComplete" {
                # insert space after value
                # MenuComplete will automatically show the ToolTip of
                # the highlighted value at the bottom of the suggestions.

                $CompletionText = $($comp.Name | __preflight_escapeStringWithSpecialChars) + $Space
                if ($ExecutionContext.SessionState.LanguageMode -eq "FullLanguage"){
                    [System.Management.Automation.CompletionResult]::new($CompletionText, "$($comp.Name)", 'ParameterValue', "$($comp.Description)")
                } else {
                    $CompletionText
                }
            }

            # TabCompleteNext and in case we get something unknown
            Default {
                # Like MenuComplete but we don't want to add a space here because
                # the user need to press space anyway to get the completion.
                # Description will not be shown because that's not possible with TabCompleteNext

                $CompletionText = $($comp.Name | __preflight_escapeStringWithSpecialChars)
                if ($ExecutionContext.SessionState.LanguageMode -eq "FullLanguage"){
                    [System.Management.Automation.CompletionResult]::new($CompletionText, "$($comp.Name)", 'ParameterValue', "$($comp.Description)")
                } else {
                    $CompletionText
                }
            }
        }

    }
}

Register-ArgumentCompleter -CommandName 'preflight' -ScriptBlock ${__preflightCompleterBlock}
"#;

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    fn run(args: &[&str]) -> (u8, String, String) {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = super::super::engine_command(&args, &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    #[test]
    fn the_root_offers_every_command() {
        let (code, out, _) = run(&["__complete", ""]);
        assert_eq!(code, 0);
        assert_eq!(
            out,
            "checks\tList all available check and service IDs that can be ignored
completion\tGenerate the autocompletion script for the specified shell
ignore\tAdd a check to the ignore list
init\tInitialize preflight configuration for your project
review\tSave a local HTML and JSON report
runs\tList local reports, newest first
scan\tScan your project for launch readiness
skill\tInstall the project agent skill
unignore\tRemove a check from the ignore list
:4
"
        );
        let (_, out, _) = run(&["__completeNoDesc", "s"]);
        assert_eq!(out, "scan\nskill\n:4\n");
        let (_, out, _) = run(&["__complete", "auth", ""]);
        assert_eq!(out, ":0\n");
    }

    #[test]
    fn a_subcommand_offers_its_own_subcommands_or_files() {
        let (_, out, _) = run(&["__complete", "completion", "f"]);
        assert_eq!(
            out,
            "fish\tGenerate the autocompletion script for fish\n:4\n"
        );
        let (_, out, _) = run(&["__complete", "completion", "fish", ""]);
        assert_eq!(out, ":4\n");
        let (_, out, _) = run(&["__complete", "scan", ""]);
        assert_eq!(out, ":0\n");
    }

    #[test]
    fn flags_are_offered_once_unless_they_repeat() {
        let (_, out, _) = run(&["__complete", "scan", "--ci", "-v", "-"]);
        assert_eq!(
            out,
            "--format\tOutput format: human or json
--help\thelp for scan
-h\thelp for scan
--only\tRun only these check/service IDs (comma-separated; see 'preflight checks')
--skip\tSkip these check/service IDs for this run (comma-separated)
:4
"
        );
        let (_, out, _) = run(&["__complete", "init", "--f"]);
        assert_eq!(out, "--force\tOverwrite an existing preflight.yml\n:4\n");
        let (_, out, _) = run(&["__complete", "scan", "--", "-"]);
        assert_eq!(out, ":0\n");
    }

    #[test]
    fn only_and_skip_offer_check_ids() {
        for args in [
            &["__complete", "scan", "--only", "s"][..],
            &["__complete", "scan", "--skip=s"],
            &["__complete", "scan", "--only", "x", "--skip", ""],
        ] {
            let (_, out, _) = run(args);
            assert!(
                out.starts_with("seo_meta\ncanonical\nstructured_data\n"),
                "{args:?}: {out}"
            );
            assert!(
                out.contains("\nindex_now\n") && !out.contains("\nindexnow\n"),
                "{args:?}"
            );
            assert!(
                out.ends_with("\ncookieyes\niubenda\n:4\n"),
                "{args:?}: {out}"
            );
            assert_eq!(out.lines().count(), 99, "{args:?}");
        }
        let (_, out, _) = run(&["__complete", "scan", "--format", ""]);
        assert_eq!(out, ":0\n");
    }

    #[test]
    fn a_removed_command_is_unknown() {
        for name in ["auth", "history", "publish"] {
            let (code, out, err) = run(&[name]);
            assert_eq!((code, out.as_str()), (64, ""));
            assert_eq!(
                err,
                format!("Error: unknown command \"{name}\" for \"preflight\"\nRun 'preflight --help' for usage.\n")
            );
        }
    }
}
