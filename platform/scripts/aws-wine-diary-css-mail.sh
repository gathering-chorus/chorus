#!/usr/bin/env bash
# @domain: deploys
# @card: #5200 — the AWS box's sign-in server sends the Wine Diary's reset email through Amazon SES.
# Runs ON THE BOX before wine-diary-css starts (aws-wine-diary-share.sh), like aws-wine-diary-accounts.sh.
#
#   aws-wine-diary-css-mail.sh <css file.json> <reset-email template> <out dir> <ses sign-in file|"">
#
# Prints the sign-in server's -c arguments on stdout, nothing else:
#   - SES sign-in present ({"user":..,"pass":..}, as jeff-ses-sender.sh stores it in SSM): builds
#     <out>/file-mail.json (file.json minus CSS's no-op sender, plus the Wine Diary reset email Override
#     pointing at the template), writes the SES sender to <out>/data.mail-sender.json 0600 (beside the
#     data, never inside it, so CSS never serves it), prints "-c <file-mail.json> -c <sender>".
#   - no SES sign-in (no SSM parameter yet): removes any stale sender and prints "-c @css:config/file.json",
#     so the box boots exactly as before #5200 (CSS keeps its no-op sender; no reset email is sent).
# The same config Library builds (shared-security apply-5196) and its reset test checks (#5198).
set -euo pipefail
base="${1:?css file.json}"; tmpl="${2:?reset email template}"; out="${3:?out dir}"; cred="${4:-}"
sender="$out/data.mail-sender.json"
if [ -z "$cred" ] || [ ! -s "$cred" ]; then
  rm -f "$sender" "$out/file-mail.json"
  echo "-c @css:config/file.json"
  exit 0
fi
[ -f "$base" ] || { echo "aws-wine-diary-css-mail: no CSS config at $base" >&2; exit 1; }
[ -f "$tmpl" ] || { echo "aws-wine-diary-css-mail: no reset email template at $tmpl" >&2; exit 1; }
mkdir -p "$out"
( umask 077; python3 -I - "$base" "$tmpl" "$cred" "$out/file-mail.json" "$sender" <<'PY'
import json, os, sys
base, tmpl, cred, mail_out, sender_out = sys.argv[1:]
cfg = json.load(open(base))
noop = "css:config/identity/email/default.json"
if noop not in cfg.get("import", []): sys.exit("aws-wine-diary-css-mail: file.json no longer imports CSS's no-op sender")
cfg["import"] = [i for i in cfg["import"] if i != noop]
cfg.setdefault("@graph", []).append({"@id": "urn:wine-diary:reset-email", "@type": "Override",
  "overrideInstance": {"@id": "urn:solid-server:default:ForgotPasswordHandler"},
  "overrideParameters": {"@type": "ForgotPasswordHandler",
    "passwordStore": {"@id": "urn:solid-server:default:PasswordStore"},
    "forgotPasswordStore": {"@id": "urn:solid-server:default:ForgotPasswordStore"},
    "templateEngine": {"@type": "StaticTemplateEngine", "templateEngine": {"@id": "urn:solid-server:default:TemplateEngine"}, "template": tmpl},
    "emailSender": {"@id": "urn:solid-server:default:EmailSender"},
    "resetRoute": {"@id": "urn:solid-server:default:ResetPasswordRoute"}}})
try: c = json.load(open(cred))
except ValueError: sys.exit("aws-wine-diary-css-mail: the SES sign-in is not JSON ({\"user\",\"pass\"} expected)")
if not (isinstance(c, dict) and c.get("user") and c.get("pass")) or "REPLACE_" in (str(c.get("user")) + str(c.get("pass"))):
    sys.exit("aws-wine-diary-css-mail: the SES sign-in has no real user/pass (empty or a REPLACE_ placeholder)")
snd = {"@context": "https://linkedsoftwaredependencies.org/bundles/npm/@solid/community-server/^7.0.0/components/context.jsonld",
  "@graph": [{"@id": "urn:solid-server:default:EmailSender", "@type": "BaseEmailSender",
    "args_senderName": "Wine Diary <no-reply@chorusconsulting.ai>",
    "args_emailConfig_host": "email-smtp.us-east-1.amazonaws.com", "args_emailConfig_port": 587,
    "args_emailConfig_auth_user": c["user"], "args_emailConfig_auth_pass": c["pass"]}]}
with open(mail_out + ".tmp", "w") as f: json.dump(cfg, f, indent=1)
os.replace(mail_out + ".tmp", mail_out)
fd = os.open(sender_out + ".tmp", os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
with os.fdopen(fd, "w") as f: json.dump(snd, f)
os.replace(sender_out + ".tmp", sender_out)
PY
)
echo "-c $out/file-mail.json -c $sender"
