# Exact render-owned copy/move destinations (spec 0053 R8). No filesystem discovery.
# Parse the live text separately: the legacy segment splitter also splits >& and
# removes parentheses from the trusted, literal git-toplevel prefix.
# One awk pass, bounded by the caller's CMD_MAX; no eval or shell word expansion.
# The awk runs byte-wise (LC_ALL=C): macOS awk aborts on a split multibyte char
# in `~` matching, and shell metacharacters and owned paths are ASCII anyway.
# A newline inside an open quote stays in the word (multi-line -m "$(cat <<EOF)");
# outside quotes it ends the segment; an unclosed quote at the end still fails.
# A "$(...)" opens its own quoting context, as in Bash (#1497): a quote inside it
# never closes the outer double quote, and its commands are checked as segments
# of their own while the enclosing word is kept for its command. An unquoted $(...)
# and a backtick substitution (quoted or not) are read the same way (#2053), so
# neither splits the enclosing segment.
# An unquoted word made only of expansions ($(...), backticks, $VAR, ${...}) can expand
# to no word at all, so the last literal operand before such a trailing run becomes the
# destination: it is blocked when it is render-owned (#2053; cp AGENTS.md $OUT blocks,
# the accepted cost of not being able to rule $OUT empty). Such a word is tagged with a
# leading \001 in tok[]; a quoted or partly literal word (/tmp/$(date), "$(mktemp)") is not.
# Heredoc bodies are NOT skipped here: the caller elides the inert ones (and their
# terminator) from the live text, and skipping on that text would hide commands.
# Exit 2: a confirmed owned destination (or an unsupported copy form). Exit 3: the
# quoting could not be parsed (open quote, dangling escape, open "$(", unterminated
# redirect operand), so a write cannot be ruled out; the verdict is the same block,
# only the caller's message differs (#1557). Exit 2 wins when both hold.
# The literal argument of a shell's -c (bash|sh|zsh|ksh|dash|ash|fish|tcsh|csh, at any
# token position, so env/xargs/find -exec need no table) is queued and re-read after the
# main pass with the same tokenizer, from a clean reading state: it reads that text exactly
# as if typed directly. At most 64 texts and 131072 bytes (= CMD_MAX, so the re-reads cost
# at most one more full pass: ~1.3s user per 100KB with macOS awk 20200816) in total; over either
# cap fails closed (exit 3). Neither eval, a variable as the script, nor a here-string/pipe
# feeding a shell is read; those forms stay declared, not covered.
# Paths are lexical against the tool cwd. Command-local directory changes,
# dynamic operands and arbitrary filesystem aliases are outside this seatbelt.
navori_copy_dest_safe() {
  # NV_COPY_WINHOST=1 only on a Windows host (Git Bash, MSYS, Cygwin): only there is an MSYS root
  # such as /c/proj a drive path; on Unix it is an ordinary directory.
  nv_cd_winhost=0
  case "$(uname -s 2>/dev/null)" in MINGW*|MSYS*|CYGWIN*) nv_cd_winhost=1 ;; esac
  LC_ALL=C NV_COPY_ROOT=${nv_project_dir:-} NV_COPY_CWD="$(payload_field cwd)" \
    NV_COPY_WINHOST=$nv_cd_winhost NV_COPY_OWNED="$nv_owned_paths" awk '
  function slashes(p) { if (windows) gsub(/\\/, "/", p); return p }
  # Windows spellings of one path folded to the drive form: the //?/ verbatim prefix dropped, an
  # MSYS /c/x turned into C:/x. Only in Windows mode.
  function driveform(p) {
    if (!windows) return p
    if (substr(p,1,4) == "//?/") p = substr(p,5)
    if (p ~ /^\/[A-Za-z](\/|$)/) p = toupper(substr(p,2,1)) ":" (length(p) > 2 ? substr(p,3) : "/")
    return p
  }
  function norm(p, context,    n,a,i,k,out) {
    p = driveform(slashes(p))
    if (index(p, "${CLAUDE_PROJECT_DIR}") == 1)
      p = root substr(p, 22)
    else if (index(p, "$CLAUDE_PROJECT_DIR") == 1)
      p = root substr(p, 20)
    else if (index(p, "$(git rev-parse --show-toplevel)") == 1)
      p = root substr(p, 33)
    # Git Bash accepts drive-qualified paths; do not prepend cwd to them.
    if (p !~ /^([A-Za-z]:)?\//) p = (context == "" ? cwd : context) "/" p
    # Pi supplies the physical Git root on macOS, but tool cwd and operands
    # can retain /var or /tmp. Fold only these fixed aliases when the trusted
    # root is under /private; never inspect or expand arbitrary symlinks.
    if (root ~ /^\/private\/(var|tmp)(\/|$)/ && p ~ /^\/(var|tmp)(\/|$)/)
      p = "/private" p
    n = split(p, a, /\//); k = 0
    for (i = 1; i <= n; i++) {
      if (a[i] == "" || a[i] == ".") continue
      if (a[i] == "..") { if (k > 0) k--; continue }
      parts[++k] = a[i]
    }
    out = ""
    for (i = 1; i <= k; i++) out = out "/" parts[i]
    return tolower(out == "" ? "/" : out)
  }
  function owned(p, tree) {
    return (p in files) || (tree && (p in dirs))
  }
  function base(p,    a,n) {
    sub(/\/+$/, "", p); n = split(p, a, /\//); return a[n]
  }
  # Queue the literal of `<shell> [options] -c <literal>` found at any token of the segment.
  # Bounded by nt, so tokens left over from an earlier segment are never read.
  function shell_lit(    j,m,x,cm,k,c,n,lit) {
    for (j = 1; j <= nt; j++) {
      if (base(tok[j]) !~ /^(bash|sh|zsh|ksh|dash|ash|fish|tcsh|csh)$/) continue
      cm = 0
      for (m = j + 1; m <= nt; m++) {
        x = tok[m]
        if (x == "--") { m++; break }
        if (x ~ /^[-+][A-Za-z]+$/) {
          n = length(x)
          for (k = 2; k <= n; k++) {
            c = substr(x,k,1)
            if (c == "c" && substr(x,1,1) == "-") cm = 1
            else if (c == "o" || c == "O") m++
          }
          continue
        }
        if (x == "--rcfile" || x == "--init-file") { m++; continue }
        if (x ~ /^--/) continue
        break
      }
      if (cm && m <= nt) {
        lit = tok[m]
        if (substr(lit,1,1) == "\001") lit = substr(lit,2)
        if (nq >= 64 || qbytes + length(lit) > 131072) qbad = 1
        else { q[++nq] = lit; qbytes += length(lit) }
      }
    }
  }
  # Literal wrapper/global options only; unsupported copy contexts fail closed.
  function check(    i,v,argc,target,dir,j2,recursive,noopts,x,s,d,j,move,wrapper,context,uncertain,k,c) {
    if (!nt) return
    shell_lit()
    i = 1; context = cwd
    while (i <= nt) {
      if (tok[i] ~ /^[A-Za-z_][A-Za-z0-9_]*=/) { i++; continue }
      wrapper = base(tok[i])
      if (wrapper != "command" && wrapper != "env" && wrapper != "nohup" && wrapper != "sudo") break
      i++
      while (i <= nt && tok[i] ~ /^-/) {
        x = tok[i++]
        if (x == "--") break
        if (wrapper == "command" && x == "-p") continue
        if (wrapper == "command" && (x == "-v" || x == "-V" || x == "--help")) return
        if (wrapper == "env" && (x == "-i" || x == "--ignore-environment")) continue
        if ((wrapper == "env" && (x == "-u" || x == "--unset")) || (wrapper == "sudo" && (x == "-u" || x == "-g"))) {
          if (i > nt) { bad = 1; return }
          i++; continue
        }
        if (wrapper == "env" && x ~ /^--unset=./) continue
        # Unknown wrapper options must not turn unrelated read-only commands
        # into managed-file rewrites. A recognizable copy still fails closed,
        # including a literal split-string argument such as env -S.
        for (j = i; j <= nt; j++)
          if (tok[j] ~ /(^|[ \t\/])(cp|mv|install|ln)([ \t]|$)/) { bad = 1; return }
        return
      }
    }
    v = base(tok[i]); i++
    if (v == "git") {
      uncertain = 0
      while (i <= nt && tok[i] ~ /^-/) {
        x = tok[i++]
        if (x == "--") break
        if (x == "--no-pager" || x == "--paginate" || x == "--literal-pathspecs") continue
        if (x == "-C") {
          if (i > nt) { bad = 1; return }
          if (tok[i] != "") context = norm(tok[i],context)
          i++; continue
        }
        if (x ~ /^-C./) { context = norm(substr(x,3),context); continue }
        if (x == "-c" || x == "--config-env" || x == "--git-dir" || x == "--work-tree" || x == "--namespace" || x == "--super-prefix") {
          if (i > nt) { bad = 1; return }
          i++; uncertain = 1; continue
        }
        # Config/work-tree/pathspec options may change operand interpretation.
        # Never discover their effects from the filesystem or execute Git.
        uncertain = 1
      }
      if (uncertain) {
        if (tok[i] == "mv") bad = 1
        return
      }
      if (tok[i] != "mv") return
      v = "mv"; i++
    }
    if (v != "cp" && v != "mv" && v != "install" && v != "ln") return
    move = (v == "mv"); argc = 0; target = ""; recursive = 0; noopts = 0
    for (; i <= nt; i++) {
      x = tok[i]
      if (!noopts && x == "--") { noopts = 1; continue }
      if (!noopts && (x == "--help" || x == "--version")) return
      if (!noopts && (x == "-t" || x == "--target-directory")) {
        if (++i > nt) { bad = 1; return }
        target = tok[i]; continue
      }
      if (!noopts && x ~ /^--target-directory=/) { target = substr(x,20); continue }
      if (!noopts && x ~ /^-t./) { target = substr(x,3); continue }
      if (!noopts && v == "install" && (x == "-m" || x == "-o" || x == "-g" || x == "--mode" || x == "--owner" || x == "--group")) {
        if (++i > nt) { bad = 1; return }; continue
      }
      if (!noopts && x ~ /^-/) {
        if (x ~ /^--(mode|owner|group)=/ || x ~ /^-[mog].+/ && v == "install") continue
        if (x ~ /^-[A-Za-z]/ && x !~ /^--/) {
          # Walk flags in order: t consumes the cluster remainder or next word.
          # Unknown/operand-taking flags cannot silently eat a source or target.
          for (k = 2; k <= length(x); k++) {
            c = substr(x,k,1)
            if (c == "t") {
              target = substr(x,k+1)
              if (target == "") {
                if (++i > nt) { bad = 1; return }
                target = tok[i]
              }
              break
            }
            if (c !~ /^[fivnsrRaPTdHLPpuvx]$/) { bad = 1; return }
            if (c ~ /^[rRa]$/) recursive = 1
          }
          continue
        }
        if (x ~ /^--(force|recursive|archive|no-target-directory|symbolic|verbose|remove-destination|preserve|no-clobber)$/) {
          if (x == "--recursive" || x == "--archive") recursive = 1
          continue
        }
        bad = 1; return
      }
      args[++argc] = x
      if (substr(x,1,1) == "\001") { args[argc] = substr(x,2); adyn[argc] = 1 }
      else adyn[argc] = 0
    }
    if (target == "") {
      if (argc < 2) return
      # Trailing run of vanishable words: the last literal before it may become the destination.
      if (adyn[argc]) {
        for (j2 = argc; j2 > 0 && adyn[j2]; j2--) ;
        if (j2 > 0 && owned(norm(args[j2],context),1)) { bad = 1; return }
      }
      target = args[argc--]
      dir = (target ~ /\/$/ || argc > 1)
    } else dir = 1
    d = norm(target,context)
    if (owned(d,0)) { bad = 1; return }
    # A directory is inferred only from exact owned descendants, not a glob.
    if (owned(d,1)) dir = 1
    for (j = 1; j <= argc; j++) {
      s = norm(args[j],context)
      if (move && owned(s,1)) { bad = 1; return }
      if (dir && owned(norm(target "/" base(args[j]),context),1)) { bad = 1; return }
      # Contents of a recursive external tree are unknown without FS discovery.
      if (recursive && owned(d,1)) { bad = 1; return }
    }
  }
  function word() { if (have) tok[++nt] = (dyn && !stat ? "\001" : "") buf; buf = ""; have = 0; dyn = 0; stat = 0 }
  function segment() { word(); check(); nt = 0 }
  # "$(...)" inside double quotes: park the outer word and its tokens, check the
  # commands of the substitution as segments of their own, then resume the word.
  # typ is "(" for $(...) and "`" for a backtick substitution; the quote state and the
  # word flags of the enclosing word come back on leave (an unquoted one makes it dynamic).
  function enter(text, typ,    i) {
    sd++; subp[sd] = 0; sbuf[sd] = text; snt[sd] = nt
    stype[sd] = typ; sq[sd] = quote; sdyn[sd] = dyn; sstat[sd] = stat
    for (i = 1; i <= nt; i++) stok[sd,i] = tok[i]
    buf = ""; have = 0; nt = 0; dyn = 0; stat = 0; quote = ""
  }
  function leave(    i) {
    nt = snt[sd]
    for (i = 1; i <= nt; i++) tok[i] = stok[sd,i]
    buf = sbuf[sd]; have = 1; quote = sq[sd]; stat = sstat[sd]
    dyn = (sdyn[sd] || quote == "") ? 1 : 0
    sd--
  }
  BEGIN {
    root = ENVIRON["NV_COPY_ROOT"]
    if (root == "") root = ENVIRON["PWD"]
    # Backslashes are separators only for Windows roots; on Unix they may
    # be literal filename characters inside shell quotes.
    windows = (root ~ /^[A-Za-z]:/ || substr(root,1,2) == "\\\\" || (ENVIRON["NV_COPY_WINHOST"] == "1" && root ~ /^\/[A-Za-z](\/|$)/))
    root = driveform(slashes(root)); cwd = driveform(slashes(ENVIRON["NV_COPY_CWD"]))
    # Use the same conservative spelling when Claude supplies the lexical root.
    if (root ~ /^\/(var|tmp)(\/|$)/) root = "/private" root
    if (cwd == "") cwd = root
    count = split(ENVIRON["NV_COPY_OWNED"], paths, "\n")
    for (z = 1; z <= count; z++) {
      p = norm(root "/" paths[z]); files[p] = 1
      # Ancestors come only from the trusted exact inventory, never a glob.
      while (p != "/") {
        sub(/\/[^\/]*$/, "", p)
        if (p == "") p = "/"
        dirs[p] = 1
      }
    }
  }
  function scan(line,    pos,c,rq,rc) {
    for (pos = 1; pos <= length(line); pos++) {
      c = substr(line,pos,1)
      if (escape) { buf = buf c; have = 1; stat = 1; escape = 0; continue }
      if (c == "\\" && quote != "\047") {
        # Within double quotes, Bash retains backslashes before ordinary
        # characters (including drive-path components such as C:\repo).
        if (quote == "\042" && pos < length(line) && substr(line,pos+1,1) !~ /[$`"\\]/) {
          buf = buf c; have = 1; stat = 1; continue
        }
        escape = 1; continue
      }
      if (quote == "\042" && substr(line,pos,32) == "$(git rev-parse --show-toplevel)") {
        buf = buf substr(line,pos,32); have = 1; stat = 1; pos += 31; continue
      }
      if (quote == "\042" && c == "$" && substr(line,pos+1,1) == "(") {
        enter(buf "$(", "("); pos++; continue
      }
      if (quote == "\042" && c == "`") { enter(buf "`", "`"); continue }
      if (quote != "") {
        if (c == quote) quote = ""
        else buf = buf c
        have = 1; stat = 1; continue
      }
      if (sd > 0) {
        # A heredoc body is free text (git commit -m "$(cat <<EOF ...)"): back
        # to the outer double quote, the pre-#1497 reading of the word.
        if (c == "<" && substr(line,pos+1,1) == "<") {
          segment(); while (sd > 0) leave()
          buf = buf c; have = 1; continue
        }
        if (stype[sd] == "`") {
          if (c == "`") { segment(); leave(); buf = buf c; have = 1; continue }
        } else if (c == "(") subp[sd]++
        else if (c == ")" && subp[sd] > 0) subp[sd]--
        else if (c == ")") { segment(); leave(); buf = buf c; have = 1; continue }
      }
      if (c == "\047" || c == "\042") { quote = c; have = 1; stat = 1; continue }
      if (substr(line,pos,21) == "${CLAUDE_PROJECT_DIR}") {
        buf = buf substr(line,pos,21); have = 1; stat = 1; pos += 20; continue
      }
      # Preserve the one supported literal substitution, without executing it.
      if (substr(line,pos,32) == "$(git rev-parse --show-toplevel)") {
        buf = buf substr(line,pos,32); have = 1; stat = 1; pos += 31; continue
      }
      if (c == "`") { enter(buf "`", "`"); continue }
      if (c == "$") {
        nx = substr(line,pos+1,1)
        if (nx == "(") { enter(buf "$(", "("); pos++; continue }
        if (substr(line,pos,19) == "$CLAUDE_PROJECT_DIR" && substr(line,pos+19,1) !~ /[A-Za-z0-9_]/) {
          buf = buf substr(line,pos,19); have = 1; stat = 1; pos += 18; continue
        }
        # An unquoted $VAR / ${...} can expand to nothing.
        if (nx ~ /[A-Za-z_]/) {
          for (e = pos + 1; substr(line,e,1) ~ /[A-Za-z0-9_]/; e++) ;
          buf = buf substr(line,pos,e - pos); have = 1; dyn = 1; pos = e - 1; continue
        }
        if (nx ~ /[0-9@*#?!$-]/) { buf = buf c nx; have = 1; dyn = 1; pos++; continue }
        if (nx == "{") {
          e = index(substr(line,pos), "}")
          e = (e ? pos + e : length(line) + 1)
          buf = buf substr(line,pos,e - pos); have = 1; dyn = 1; pos = e - 1; continue
        }
      }
      if (c == "#" && !have) break
      if (c == ">" || c == "<" || (c == "&" && substr(line,pos+1,1) == ">")) {
        if (have && buf ~ /^[0-9]+$/) { buf = ""; have = 0; dyn = 0; stat = 0 } else word()
        # Redirection operators and their single quoted/unquoted operand.
        while (substr(line,pos,1) ~ /[<>&|]/ && pos <= length(line)) pos++
        while (substr(line,pos,1) ~ /[ \t]/ && pos <= length(line)) pos++
        rq = ""
        for (; pos <= length(line); pos++) {
          rc = substr(line,pos,1)
          if (rq != "") { if (rc == rq) rq = ""; continue }
          if (rc == "\047" || rc == "\042") { rq = rc; continue }
          if (rc ~ /[ \t;&|]/ || (sd > 0 && rc == ")")) break
        }
        if (rq != "") qbad = 1
        pos--; continue
      }
      if (c ~ /[;&|(){}]/) { segment(); continue }
      if (c ~ /[ \t]/) { word(); continue }
      buf = buf c; have = 1; stat = 1
    }
    if (escape) escape = 0
    else if (quote != "") { buf = buf "\n"; have = 1; stat = 1 }
    else segment()
  }
  { scan($0) }
  function close_reading() { if (quote != "" || escape || sd > 0) qbad = 1; segment() }
  END {
    close_reading()
    # Each queued literal is read from a clean state (tok[] included, so no token of an
    # earlier text is visible); the queue can grow while it is drained.
    for (qi = 1; qi <= nq; qi++) {
      quote = ""; escape = 0; sd = 0; buf = ""; have = 0; dyn = 0; stat = 0; nt = 0; delete tok
      n = split(q[qi], recs, "\n")
      for (ri = 1; ri <= n; ri++) scan(recs[ri])
      close_reading()
    }
    exit (bad ? 2 : qbad ? 3 : 0)
  }
  ' <<EOF
$live
EOF
}
