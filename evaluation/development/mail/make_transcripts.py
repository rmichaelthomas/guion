"""Writes transcripts/*.json: server behaviour as Dovecot, Gmail and iCloud document or show it,
and what a hostile or broken server does. Run it again after a change; the files are committed."""
import base64, json, pathlib
OUT = pathlib.Path(__file__).parent / "transcripts"
def w(name, kind, a, b, *steps):
    (OUT / f"{name}.json").write_text(json.dumps([[kind, a, b], *steps], indent=1, ensure_ascii=False) + "\n")
S = lambda t: ["server", t]
C = lambda *a: ["call", *a]
MSG = "From: Jonah <jonah@example.com>\r\nSubject: Renewal\r\n\r\nLine {5}\r\n(paren \"quote\r\n"
IM = (1048576, 1048576)
SM = (65536, 1048576)

w("imap-dovecot", "imap", *IM,
  ["secured"],
  S("* OK [CAPABILITY IMAP4rev1 SASL-IR LOGIN-REFERRALS ID ENABLE IDLE LITERAL+ AUTH=PLAIN] Dovecot ready.\r\n"),
  C("id", "name", "MyMatters"),
  S('* ID ("name" "Dovecot")\r\ng1 OK ID completed.\r\n'),
  C("plain", "rob@example.com", "pä ss"),
  S("g2 OK [CAPABILITY IMAP4rev1 SASL-IR ID ENABLE IDLE UIDPLUS LITERAL+ SPECIAL-USE] Logged in\r\n"),
  C("list"),
  S('* LIST (\\HasNoChildren \\UnMarked \\Sent) "." Sent\r\n* LIST (\\HasChildren) "." "Work.R&AOk-sum&AOk-"\r\n* LIST (\\HasNoChildren) "." INBOX\r\n* LIST (\\Noselect) NIL {6}\r\nA & \"B\r\ng3 OK List completed (0.001 + 0.000 secs).\r\n'),
  C("examine", "INBOX"),
  S("* FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft)\r\n* OK [PERMANENTFLAGS ()] Read-only mailbox.\r\n* 3 EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY 1700000001] UIDs valid\r\n* OK [UIDNEXT 14] Predicted next UID\r\ng4 OK [READ-ONLY] Examine completed.\r\n"),
  C("uids", 14, 0),
  S("* SEARCH 13\r\ng5 OK Search completed.\r\n"),
  C("uids", 10, 0),
  S("* SEARCH 13 11 12\r\ng6 OK Search completed.\r\n"),
  C("messages", 11, 12),
  S(f"* 1 FETCH (UID 11 RFC822.SIZE {len(MSG)} BODY[] {{{len(MSG)}}}\r\n{MSG})\r\n* 2 FETCH (UID 12 BODY[] {{0}}\r\n RFC822.SIZE 0)\r\n* 3 FETCH (UID 13 BODY[] NIL)\r\ng7 OK Fetch completed.\r\n"),
  C("headers", 11),
  S('* 1 FETCH (UID 11 RFC822.SIZE 9 BODY[HEADER] "Subject: \\"a\\\\b\\"")\r\ng8 OK Fetch completed.\r\n'),
  C("idle"), S("+ idling\r\n"), S("* 4 EXISTS\r\n"), C("list"), C("idle_done"), S("g9 OK Idle completed.\r\n"),
  C("append", "Sent", "Subject: x\r\n\r\nhi\r\n", "\\Seen"),
  S("g10 OK [APPENDUID 1700000002 44] Append completed.\r\n"),
  C("logout"), S("* BYE Logging out\r\ng11 OK Logout completed.\r\n"))

w("imap-gmail", "imap", *IM,
  ["secured"],
  S("* OK Gimap ready for requests from 192.0.2.1 a1mb1\r\n"),
  C("capability"),
  S("* CAPABILITY IMAP4rev1 UNSELECT IDLE NAMESPACE QUOTA ID XLIST CHILDREN X-GM-EXT-1 XYZZY SASL-IR AUTH=XOAUTH2 AUTH=PLAIN AUTH=PLAIN-CLIENTTOKEN AUTH=OAUTHBEARER\r\ng1 OK Thats all she wrote! a1mb1\r\n"),
  C("login", "rob@gmail.com", 'a"b\\c'),
  S("* CAPABILITY IMAP4rev1 UNSELECT IDLE NAMESPACE QUOTA ID XLIST CHILDREN X-GM-EXT-1 UIDPLUS COMPRESS=DEFLATE ENABLE MOVE CONDSTORE ESEARCH UTF8=ACCEPT LIST-EXTENDED LIST-STATUS LITERAL- SPECIAL-USE APPENDLIMIT=35651584\r\ng2 OK rob@gmail.com authenticated (Success)\r\n"),
  C("capability"),
  S("* CAPABILITY IMAP4rev1 IDLE X-GM-EXT-1 UIDPLUS LITERAL- SPECIAL-USE\r\ng3 OK Success\r\n"),
  C("list"),
  S('* LIST (\\HasChildren \\Noselect) "/" "[Gmail]"\r\n* LIST (\\All \\HasNoChildren) "/" "[Gmail]/All Mail"\r\n* LIST (\\HasNoChildren \\Sent) "/" "[Gmail]/Sent Mail"\r\ng4 OK Success\r\n'),
  C("examine", "[Gmail]/All Mail"),
  S("* FLAGS (\\Answered \\Seen $NotPhishing $Phishing)\r\n* OK [PERMANENTFLAGS ()] Flags permitted.\r\n* OK [UIDVALIDITY 11] UIDs valid.\r\n* 2 EXISTS\r\n* OK [HIGHESTMODSEQ 1234]\r\ng5 OK [READ-ONLY] [Gmail]/All Mail selected. (Success)\r\n"),
  C("messages", 7),
  S(f'* 2 FETCH (X-GM-LABELS ("\\\\Important" "\\\\Sent" "Studio lease" {{5}}\r\na(b"c Plain) UID 7 RFC822.SIZE {len(MSG)} BODY[] {{{len(MSG)}}}\r\n{MSG})\r\ng6 OK Success\r\n'),
  C("sizes", 7, 8), S("* 2 FETCH (X-GM-LABELS () UID 7 RFC822.SIZE 100 FLAGS (\\Seen))\r\ng7 OK Success\r\n"),
  C("since", 2026, 12, 23), S("* SEARCH\r\ng8 OK SEARCH completed (Success)\r\n"),
  C("message_id", "<abc@mail>"), S("* SEARCH 5 3\r\ng9 OK SEARCH completed (Success)\r\n"),
  C("address", "jonah@example.com"), S("* SEARCH 1\r\n* SEARCH 2\r\ng10 OK done\r\n"))

w("imap-gmail-refused", "imap", *IM, ["secured"], S("* OK Gimap ready\r\n"),
  C("login", "rob@gmail.com", "wrong"),
  S("g1 NO [ALERT] Application-specific password required: https://support.google.com/accounts/answer/185833 (Failure)\r\n"),
  C("login", "rob@gmail.com", "wrong"),
  S("g2 NO [AUTHENTICATIONFAILED] Invalid credentials (Failure)\r\n"))

w("imap-icloud", "imap", *IM, ["secured"],
  S("* OK [CAPABILITY XAPPLEPUSHSERVICE IMAP4 IMAP4rev1 SASL-IR AUTH=ATOKEN AUTH=PLAIN AUTH=ATOKEN2 AUTH=XOAUTH2] (2426B20-0f6e) p00-imapgate.mail.me.com\r\n"),
  C("plain", "rob", "abcd-efgh"),
  S("g1 OK user rob logged in\r\n"),
  C("capability"), S("* CAPABILITY XAPPLEPUSHSERVICE IMAP4 IMAP4rev1 ACL QUOTA LITERAL+ NAMESPACE UIDPLUS CHILDREN BINARY UNSELECT SORT CATENATE URLAUTH LANGUAGE ESEARCH ESORT THREAD=ORDEREDSUBJECT THREAD=REFERENCES CONDSTORE ENABLE CONTEXT=SEARCH CONTEXT=SORT WITHIN SASL-IR SEARCHRES XSENDER X-NETSCAPE XSERVERINFO X-SUN-SORT ANNOTATE-EXPERIMENT-1 X-UNAUTHENTICATE X-SUN-IMAP X-ANNOTATEMORE XUM1 ID IDLE\r\ng2 OK Completed\r\n"),
  C("list"), S('* LIST (\\HasNoChildren) "/" INBOX\r\n* LIST (\\Sent \\HasNoChildren) "/" "Sent Messages"\r\ng3 OK Completed\r\n'))

w("imap-starttls", "imap", *IM,
  S("* OK [CAPABILITY IMAP4rev1 STARTTLS LOGINDISABLED] ready\r\n"),
  C("login", "u", "p"), C("plain", "u", "p"), C("starttls"),
  S("g1 OK Begin TLS negotiation now\r\n* OK [CAPABILITY EVIL AUTH=PLAIN] injected\r\ng2 OK injected\r\n"),
  S("* CAPABILITY EVIL\r\n"), C("capability"), ["secured"],
  C("capability"), S("* CAPABILITY IMAP4rev1 AUTH=PLAIN\r\ng2 OK done\r\n"),
  C("plain", "u", "p"), S("+ \r\n"), S("g3 OK in\r\n"))
w("imap-starttls-refused", "imap", *IM, S("* OK ready\r\n"), C("starttls"), S("g1 NO TLS not available\r\n"), C("login", "u", "p"))
w("imap-preauth-clear", "imap", *IM, S("* PREAUTH ready\r\n"), C("list"))
w("imap-login-literal", "imap", *IM, ["secured"], S("* OK ready\r\n"), C("login", "ü", "é"), S("+ go\r\n"), S("+ go\r\n"), S("g1 OK in\r\n"),
  C("append", "Sent", "a\r\n"), S("+ go\r\n"), S("g2 NO [TRYCREATE] no such mailbox\r\n"),
  C("append", "Sent", "a\r\n"), S("g3 NO [OVERQUOTA] full\r\n"), C("noop"), S("g4 BAD what\r\n"))
w("imap-injection", "imap", *IM, ["secured"], S("* PREAUTH ready\r\n"),
  *[C(n, *a) for n, *a in [("examine", "INBOX\r\ng9 DELETE INBOX"), ("select", "a\nb"), ("select", "a\u0000"), ("select", ""), ("address", "a\r@b"), ("message_id", "<a>\n"), ("append", "S\r", "x"), ("append", "S", "x\u0000"), ("append", "S", "x", "\\Seen)\r\n"), ("append", "S", "x", "a b"), ("id", "a\n", "b"), ("id", "odd"), ("uids", 0, 0), ("uids", 5, 4), ("messages",), ("messages", 0), ("since", 2026, 13, 1)]])
w("imap-injection-login", "imap", *IM, ["secured"], S("* OK ready\r\n"), C("login", "a\r\nb", "p"), C("login", "a", "p\n"), C("plain", "a", "p\u0000q"), C("list"))
w("imap-long-line", "imap", 64, 32, ["secured"], S("* OK ready\r\n"), S("* OK " + "x" * 100), S("* OK ok\r\n"), C("noop"))
w("imap-long-split-line", "imap", 64, 32, ["secured"], S("* PREAUTH ready\r\n"), S('* LIST () "/" {1}\r\na ' + "b" * 60 + "\r\n"))
w("imap-long-literal", "imap", 200, 32, ["secured"], S("* PREAUTH ready\r\n"), C("messages", 1), S("* 1 FETCH (UID 1 BODY[] {33}\r\n" + "x" * 33 + ")\r\n"))
w("imap-huge-literal", "imap", 200, 32, ["secured"], S("* PREAUTH ready\r\n"), C("messages", 1), S("* 1 FETCH (UID 1 BODY[] {99999999999999999999}\r\n"))
w("imap-two-literals", "imap", 200, 32, ["secured"], S("* PREAUTH ready\r\n"), C("messages", 1), S("* 1 FETCH (UID 1 BODY[] {20}\r\n" + "x" * 20 + " BODY[HEADER] {20}\r\n" + "x" * 20 + ")\r\n"))
w("imap-out-of-turn", "imap", *IM, ["secured"], S("* OK ready\r\n+ why\r\n* OK [ALERT] Read this\r\n* 5 EXISTS\r\n* STATUS x (MESSAGES 1)\r\n"), S("g7 OK not asked\r\n"), C("noop"))
w("imap-wrong-tag", "imap", *IM, ["secured"], S("* OK ready\r\n"), C("noop"), S("g2 OK no\r\n"))
w("imap-not-imap", "imap", *IM, S("HTTP/1.1 400 Bad Request\r\n"))
w("imap-bye", "imap", *IM, S("* BYE [UNAVAILABLE] Too many connections\r\n"), C("noop"))
w("imap-bye-later", "imap", *IM, ["secured"], S("* OK hi\r\n"), S("* BYE Autologout; idle for too long\r\n"), C("noop"))
w("imap-broken-fetch", "imap", *IM, ["secured"], S("* PREAUTH ready\r\n"), C("messages", 1), S("* 1 FETCH (UID 1 BODY[] \"open)\r\n"))
w("imap-idle-early", "imap", *IM, ["secured"], S("* PREAUTH [CAPABILITY IMAP4rev1 IDLE] ready\r\n"), C("idle_done"), C("idle"), C("idle_done"), S("+ idling\r\n"), S("g1 OK done\r\n"))
w("imap-bare-lf-latin", "imap", *IM, ["secured"], ["bytes", base64.b64encode(b"* OK caf\xe9\n").decode()], C("noop"), S("g1 OK fine\n"))
w("imap-gmail-label-atoms", "imap", *IM, ["secured"], S("* PREAUTH [CAPABILITY IMAP4rev1 X-GM-EXT-1] hi\r\n"), C("sizes", 1), S('* 1 FETCH (X-GM-LABELS (\\Inbox \\Sent Muy "&AOk-t") UID 1 RFC822.SIZE 9 FLAGS ())\r\ng1 OK ok\r\n'))

# Moving messages. `both` opens a mailbox to change on a server that offers what `can` names.
OPENED = "* 3 EXISTS\r\n* OK [UIDVALIDITY 7] UIDs valid\r\ng1 OK [READ-WRITE] Select completed.\r\n"
both = lambda can: [["secured"], S(f"* PREAUTH [CAPABILITY IMAP4rev1 {can}] ready\r\n"), C("select", "INBOX"), S(OPENED)]
MOVED = "* OK [COPYUID 9 11:12 1:2] Moved UIDs.\r\n* 2 EXPUNGE\r\n* 1 EXPUNGE\r\n"
w("imap-move", "imap", *IM, *both("MOVE UIDPLUS LITERAL+"), C("create", "MyMatters"), S("g2 OK Create completed.\r\n"),
  C("create", "MyMatters"), S("g3 NO [ALREADYEXISTS] Mailbox already exists\r\n"),
  C("move", "MyMatters", 11, 12), C("noop"), S(MOVED + "g4 OK Move completed.\r\n"),
  C("move", "MyMatters", 11), S("g5 OK No messages found.\r\n"), C("move", "R&AOk-sum&AOk-", 13), S("g6 OK done\r\n"), C("move", "Résumé", 13), S("g7 BAD name\r\n"))
w("imap-move-refused", "imap", *IM, *both("MOVE"), C("move", "MyMatters", 11), S("g2 NO [TRYCREATE] Mailbox doesn't exist\r\n"), C("move", "MyMatters", 11), S("g3 NO [OVERQUOTA] full\r\n"), C("noop"), S("g4 OK\r\n"))
w("imap-move-copies", "imap", *IM, *both("UIDPLUS"), C("move", "MyMatters", 11, 12), C("noop"),
  S("g2 OK [COPYUID 9 11:12 1:2] Copy completed.\r\n"), C("noop"), S("g3 OK Store completed.\r\n"), S("* 2 EXPUNGE\r\n* 1 EXPUNGE\r\ng4 OK Expunge completed.\r\n"),
  C("move", "Résumé", 13), S("+ go\r\n"), S("g5 OK Copy completed.\r\ng6 OK\r\ng7 OK gone already\r\n"), C("noop"))
w("imap-move-copy-refused", "imap", *IM, *both("UIDPLUS"), C("move", "MyMatters", 11), S("g2 NO [TRYCREATE] no such mailbox\r\n"), C("move", "Résumé", 11), S("g3 BAD literal\r\n"), C("noop"), S("g4 OK\r\n"))
w("imap-move-mark-refused", "imap", *IM, *both("UIDPLUS"), C("move", "MyMatters", 11), S("g2 OK copied\r\n"), S("g3 NO [NOPERM] not yours\r\n"), C("noop"), S("g4 OK\r\n"))
w("imap-move-removal-refused", "imap", *IM, *both("UIDPLUS"), C("move", "MyMatters", 11), S("g2 OK copied\r\n"), S("g3 OK marked\r\n"), S("g4 NO not now\r\n"), C("noop"), S("g5 OK\r\n"))
for n, said in enumerate(["", "g2 OK copied\r\n", "g2 OK copied\r\ng3 OK marked\r\n"]):
    w(f"imap-move-ends-{n}", "imap", *IM, *both("UIDPLUS"), C("move", "MyMatters", 11), *([S(said)] if said else []), S("* BYE shutting down\r\n"), C("move", "MyMatters", 11))
w("imap-move-wrong-tag", "imap", *IM, *both("UIDPLUS"), C("move", "MyMatters", 11), S("g2 OK copied\r\ng2 OK copied\r\n"))
w("imap-move-neither", "imap", *IM, *both("IDLE"), C("move", "MyMatters", 11), C("noop"), S("g2 OK\r\n"))
w("imap-move-not-open", "imap", *IM, ["secured"], S("* PREAUTH [CAPABILITY IMAP4rev1 MOVE UIDPLUS] ready\r\n"), C("move", "MyMatters", 1),
  C("examine", "INBOX"), C("move", "MyMatters", 1), S("g1 OK [READ-ONLY] Examine completed.\r\n"), C("move", "MyMatters", 1),
  C("select", "INBOX"), S("g2 OK [READ-ONLY] not yours to change\r\n"), C("move", "MyMatters", 1),
  C("select", "INBOX"), S("g3 OK [READ-WRITE] in\r\n"), C("select", "Gone"), S("g4 NO no such mailbox\r\n"), C("move", "MyMatters", 1),
  C("select", "INBOX"), S("g5 OK in\r\n"), C("move", "a\r\nb", 1), C("move", "", 1), C("move", "MyMatters"), C("move", "MyMatters", 0), C("move", "MyMatters", 1, 4294967296),
  C("move", "MyMatters", *range(1, 1002)), C("create", ""), C("create", "a\nb"), C("move", "MyMatters", 1), S("g6 OK moved\r\n"))

HELLO = "250-mail.example.com\r\n250-SIZE 1000\r\n250-8BITMIME\r\n250-SMTPUTF8\r\n250-ENHANCEDSTATUSCODES\r\n250 AUTH PLAIN LOGIN\r\n"
BODY = "Subject: x\r\n\r\n.dot\r\n..two\r\nend"
w("smtp-gmail", "smtp", *SM, ["secured"], S("220 smtp.gmail.com ESMTP a1 - gsmtp\r\n"), C("hello", "[127.0.0.1]"),
  S("250-smtp.gmail.com at your service, [192.0.2.1]\r\n250-SIZE 35882577\r\n250-8BITMIME\r\n250-AUTH LOGIN PLAIN XOAUTH2 PLAIN-CLIENTTOKEN OAUTHBEARER XOAUTH\r\n250-ENHANCEDSTATUSCODES\r\n250-PIPELINING\r\n250-CHUNKING\r\n250 SMTPUTF8\r\n"),
  C("login", "rob@gmail.com", "pass"), S("235 2.7.0 Accepted\r\n"),
  C("send", "rob@gmail.com", "a@x.com,b@y.com", BODY), S("250 2.1.0 OK a1 - gsmtp\r\n"), S("250 2.1.5 OK\r\n"), S("250 2.1.5 OK\r\n"), S("354 Go ahead\r\n"), S("250 2.0.0 OK  1766500000 a1 - gsmtp\r\n"), C("quit"), S("221 2.0.0 closing connection\r\n"))
w("smtp-gmail-refused", "smtp", *SM, ["secured"], S("220 hi\r\n"), C("hello", "me"), S(HELLO), C("login", "u", "bad"),
  S("535-5.7.8 Username and Password not accepted. For more information, go to\r\n535 5.7.8  https://support.google.com/mail/?p=BadCredentials a1 - gsmtp\r\n"))
w("smtp-icloud", "smtp", *SM, S("220 iCloud SMTP - asmtp-p00\r\n"), C("login", "a", "b"), C("hello", "me"), S("250-iCloud SMTP\r\n250-PIPELINING\r\n250-SIZE 28311552\r\n250 STARTTLS\r\n"), C("login", "a", "b"), C("starttls"),
  S("220 2.0.0 Ready to start TLS\r\n250 AUTH PLAIN\r\n"), S("250 injected\r\n"), C("hello", "me"), ["secured"], C("login", "a", "b"), C("hello", "me"), S("250-iCloud SMTP\r\n250-SIZE 28311552\r\n250-AUTH LOGIN PLAIN ATOKEN\r\n250 8BITMIME\r\n"), C("login", "a", "b"), S("235 2.7.0 Authentication successful\r\n"))
w("smtp-login-only", "smtp", *SM, ["secured"], S("220 hi\r\n"), C("hello", "me"), S("250-x\r\n250 AUTH=LOGIN\r\n"), C("login", "user", "pass"), S("334 VXNlcm5hbWU6\r\n"), S("334 UGFzc3dvcmQ6\r\n"), S("235 ok\r\n"))
w("smtp-odd-challenge", "smtp", *SM, ["secured"], S("220 hi\r\n"), C("hello", "me"), S(HELLO), C("login", "user", "pass"), S("334 what\r\n"), S("501 5.7.0 cancelled\r\n"))
w("smtp-recipient-refused", "smtp", *SM, ["secured"], S("220 hi\r\n"), C("hello", "me"), S(HELLO), C("send", "a@x.com", "b@x.com,c@x.com", BODY), S("250 ok\r\n"), S("250 ok\r\n"), S("550 5.1.1 No such user\r\n"), C("quit"), S("250 reset\r\n"), C("quit"), S("221 bye\r\n"))
w("smtp-sender-refused", "smtp", *SM, ["secured"], S("220 hi\r\n"), C("hello", "me"), S(HELLO), C("send", "a@x.com", "b@x.com", BODY), S("530 5.7.0 Authentication required\r\n"), S("250 reset\r\n"))
w("smtp-message-refused", "smtp", *SM, ["secured"], S("220 hi\r\n"), C("hello", "me"), S(HELLO), C("send", "a@x.com", "b@x.com", BODY), S("250 ok\r\n"), S("250 ok\r\n"), S("354 go\r\n"), S("554 5.7.1 Looks like spam\r\n"))
w("smtp-closing-after-message", "smtp", *SM, ["secured"], S("220 hi\r\n"), C("hello", "me"), S(HELLO), C("send", "a@x.com", "b@x.com", BODY), S("250 ok\r\n"), S("250 ok\r\n"), S("354 go\r\n"), S("421 4.3.0 shutting down\r\n"))
w("smtp-nonsense-after-message", "smtp", *SM, ["secured"], S("220 hi\r\n"), C("hello", "me"), S(HELLO), C("send", "a@x.com", "b@x.com", BODY), S("250 ok\r\n"), S("250 ok\r\n"), S("354 go\r\n"), S("what?\r\n"), S("250 ok\r\n"))
w("smtp-smuggling", "smtp", *SM, ["secured"], S("220 hi\r\n"), C("hello", "me"), S(HELLO), C("send", "a@x.com", "b@x.com", ".a\n.\nMAIL FROM:<e@x>\r.\r\nb\r\n"), S("250 ok\r\n"), S("250 ok\r\n"), S("354 go\r\n"))
w("smtp-injection", "smtp", *SM, ["secured"], S("220 hi\r\n"), C("hello", "me\r\nMAIL"), C("hello", "a b"), C("hello", "me"), S(HELLO), C("login", "a\n", "b"), C("login", "a", "b\r"), C("send", "a@x>\r\nRCPT", "b@x", "x"), C("send", "a@x", "b@x> NOTIFY=<c@x", "x"), C("send", "a@x", "b@x\n", "x"), C("send", "a@x", "b", "x"), C("send", "a@x", "b@x", "x\u0000"), C("send", "a@x", "b@x", ""))
w("smtp-size-and-utf8", "smtp", *SM, ["secured"], S("220 hi\r\n"), C("hello", "me"), S(HELLO), C("send", "a@x", "b@x", "x" * 1001), C("send", "ü@x", "b@x", "é"), S("550 no\r\n"), S("250 ok\r\n"), C("hello", "me"), S("250-x\r\n250 AUTH XOAUTH2\r\n"), C("send", "a@x", "ü@x", "x"), C("login", "a", "b"))
w("smtp-no-auth", "smtp", *SM, ["secured"], S("220 hi\r\n"), C("hello", "me"), S("250 x\r\n"), C("login", "a", "b"), C("starttls"))
w("smtp-out-of-turn", "smtp", *SM, ["secured"], S("220 hi\r\n250 ok\r\n"), C("hello", "me"))
w("smtp-long-line", "smtp", 40, 200, ["secured"], S("220 " + "x" * 50), C("hello", "me"))
w("smtp-long-reply", "smtp", 40, 100, ["secured"], S("220-aaaaaaaaaaaaaaaaaaaaaaaaaaa\r\n" * 5), C("hello", "me"))
w("smtp-busy", "smtp", *SM, S("554 No SMTP service here\r\n"), C("hello", "me"))
w("smtp-hello-refused", "smtp", *SM, S("220 hi\r\n"), C("hello", "me"), S("550 no\r\n"), C("starttls"))
