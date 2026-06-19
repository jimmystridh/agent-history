pub(crate) fn print_shell_init(shell: &str) {
    let binary_name = std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| "agent-history".to_string());

    match shell {
        "zsh" | "bash" => {
            println!(
                r#"# agent-history shell integration
# Add this to your ~/.{shell}rc:
#   eval "$(agent-history init {shell})"

agent-history() {{
    local cd_file="/tmp/agent-history-cd.$$"
    local exit_code

    # Run the real binary with the CD file path
    __AGENT_HISTORY_CD_FILE__="$cd_file" command {binary} "$@"
    exit_code=$?

    # Check if the binary wrote a directory to cd to
    if [[ -f "$cd_file" ]]; then
        local cd_path="$(cat "$cd_file")"
        rm -f "$cd_file"
        if [[ -n "$cd_path" && -d "$cd_path" ]]; then
            cd "$cd_path"
        fi
    fi

    return $exit_code
}}"#,
                shell = shell,
                binary = binary_name,
            );
        }
        "fish" => {
            println!(
                r#"# agent-history shell integration for fish
# Add this to your ~/.config/fish/config.fish:
#   agent-history init fish | source

function agent-history
    set -l cd_file "/tmp/agent-history-cd.$fish_pid"
    set -lx __AGENT_HISTORY_CD_FILE__ "$cd_file"

    command {binary} $argv
    set -l exit_code $status

    # Check if the binary wrote a directory to cd to
    if test -f "$cd_file"
        set -l cd_path (cat "$cd_file")
        rm -f "$cd_file"
        if test -n "$cd_path" -a -d "$cd_path"
            cd $cd_path
        end
    end

    return $exit_code
end"#,
                binary = binary_name,
            );
        }
        _ => {
            eprintln!(
                "Unsupported shell: {}. Supported shells: zsh, bash, fish",
                shell
            );
            std::process::exit(1);
        }
    }
}
