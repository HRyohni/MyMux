/** English for the main strings, keyed by the Croatian original. */
const en: Record<string, string> = {
  // agent.ts
  'Novi razgovor': 'New conversation',
  'Prozor još nije spreman': 'The window is not ready yet',
  'Zahtjev prekinut': 'Request aborted',
  'Imaš browser panel koji korisnik vidi uživo u aplikaciji (alati mcp__mymux__browser_*). Koristi ga za web, PDF-ove i lokalne dokumente umjesto WebFetch-a kad korisnik želi nešto vidjeti. U aplikaciji mogu biti otvoreni i drugi razgovori s Claudeom: mcp__mymux__session_list ih nabraja, a mcp__mymux__session_send im šalje poruku (korisnik to odobrava). Koristi ih samo kad korisnik traži suradnju između razgovora. Za prijavu na stranice koristi mcp__mymux__browser_login sa spremljenim računom; nikad ne traži lozinku u razgovoru.':
    'You have a browser panel that the user sees live in the app (tools mcp__mymux__browser_*). Use it for the web, PDFs and local documents instead of WebFetch when the user wants to see something. Other conversations with Claude may also be open in the app: mcp__mymux__session_list lists them and mcp__mymux__session_send sends them a message (the user approves it). Use them only when the user asks for conversations to work together. To sign in to websites, use mcp__mymux__browser_login with a saved account; never ask for a password in the conversation.',
  'Slika': 'Image',
  'Korisnik je odbio': 'The user declined',
  'Prijavi se na trenutnu stranicu računom koji je korisnik spremio u mymuxu. Bez argumenta vraća popis računa. Prvo otvori stranicu za prijavu. Korisnik odobrava prijavu, a lozinku nikad ne vidiš. Nikad ne traži lozinku u razgovoru.':
    'Sign in to the current page with an account the user saved in mymux. Without an argument it returns the list of accounts. Open the login page first. The user approves the sign-in, and you never see the password. Never ask for a password in the conversation.',
  'Naziv spremljenog računa': 'Name of the saved account',
  'Korisnik nema spremljenih računa (Postavke → Prijave).': 'The user has no saved accounts (Settings → Logins).',
  'Browser nije dostupan.': 'The browser is not available.',
  'Popis drugih razgovora otvorenih u aplikaciji: id, naslov, radna mapa i stanje.': 'List of other conversations open in the app: id, title, working folder and state.',
  'radi': 'working',
  'slobodan': 'idle',
  'Nema drugih otvorenih razgovora.': 'No other conversations are open.',
  'Pošalji poruku drugom razgovoru (id iz session_list). Ako taj razgovor trenutno radi, poruka čeka u njegovom redu. Odgovor ne stiže automatski: zamoli primatelja da ti odgovori istim alatom ako ga trebaš.':
    'Send a message to another conversation (id from session_list). If that conversation is currently working, the message waits in its queue. No reply comes back automatically: ask the recipient to answer you with the same tool if you need one.',
  'Razgovor s tim id-em nije otvoren.': 'No conversation with that id is open.',
  '[Poruka iz razgovora "{title}", id {id}]': '[Message from conversation "{title}", id {id}]',
  'Poslano razgovoru "{title}".': 'Sent to conversation "{title}".',
  '5 sati': '5 hours',
  '7 dana': '7 days',
  'Poruka nije pronađena u transkriptu': 'Message not found in the transcript',
  'Ova verzija SDK-a ne podržava Remote Control': 'This SDK version does not support Remote Control',
  'Remote Control nije vratio poveznicu': 'Remote Control did not return a link',
  'Sesija miruje': 'The session is asleep',
  'Nepoznata sesija {id}': 'Unknown session {id}',

  // browserTools.ts
  '… (skraćeno, ukupno {n} znakova)': '… (truncated, {n} characters in total)',
  '… (više od 200 elemenata, prikazano prvih 200)': '… (more than 200 elements, showing the first 200)',
  'Prijava je u tijeku, pokušaj ponovno za trenutak': 'A sign-in is in progress, try again in a moment',
  'Otvori URL u browser panelu koji korisnik vidi. Vraća naslov i kratki snapshot.': 'Open a URL in the browser panel the user sees. Returns the title and a short snapshot.',
  'Puni URL ili domena': 'Full URL or domain',
  'Otvori lokalnu datoteku (PDF, slika, HTML, tekst) u browser panelu da je korisnik vidi.': 'Open a local file (PDF, image, HTML, text) in the browser panel so the user can see it.',
  'Apsolutna putanja ili relativna prema radnoj mapi': 'Absolute path or relative to the working folder',
  'Otvoreno: {url}': 'Opened: {url}',
  'Naslov: {title}': 'Title: {title}',
  '(bez naslova)': '(untitled)',
  'Trenutni URL, naslov i popis vidljivih interaktivnih elemenata s referencama (e1, e2…) za klik/upis, plus struktura stranice.':
    'Current URL, title and a list of visible interactive elements with refs (e1, e2…) for clicking/typing, plus the page structure.',
  'Vrati vidljivi tekst stranice (innerText), skraćen.': 'Return the visible text of the page (innerText), truncated.',
  'Klikni element po referenci iz snapshota (npr. "e12"). Nakon navigacije reference zastarijevaju, napravi novi snapshot.':
    'Click an element by its ref from the snapshot (e.g. "e12"). Refs go stale after navigation, so take a new snapshot.',
  'Upiši tekst u polje po referenci. Opcionalno pritisni Enter nakon upisa.': 'Type text into a field by ref. Optionally press Enter afterwards.',
  'Upisano u {ref} i poslano.': 'Typed into {ref} and submitted.',
  'Upisano u {ref}.': 'Typed into {ref}.',
  'Odaberi opciju u <select> elementu po referenci (vrijednost ili vidljivi tekst).': 'Choose an option in a <select> element by ref (value or visible text).',
  'Odabrano "{value}" u {ref}.': 'Selected "{value}" in {ref}.',
  'Pritisni tipku na stranici (npr. "Enter", "Escape", "PageDown", "Control+f").': 'Press a key on the page (e.g. "Enter", "Escape", "PageDown", "Control+f").',
  'Pritisnuto {key}.': 'Pressed {key}.',
  'Skrolaj stranicu gore ili dolje za zadani broj piksela (zadano 600).': 'Scroll the page up or down by the given number of pixels (default 600).',
  'Skrolano. Pozicija: {pos}px.': 'Scrolled. Position: {pos}px.',
  'Snimi sliku browser panela i vrati je kao sliku (koristi kad raspored ili vizualni sadržaj nije jasan iz snapshota).':
    'Take a screenshot of the browser panel and return it as an image (use it when the layout or visual content is unclear from the snapshot).',
  'Izvrši JavaScript izraz u stranici i vrati rezultat (JSON).': 'Evaluate a JavaScript expression in the page and return the result (JSON).',
  'Vrati se na prethodnu stranicu.': 'Go back to the previous page.',
  'Upravljaj tabovima browser panela: popis (list), novi tab (new, opcionalno s URL-om), prebaci (select) ili zatvori (close) tab. Tab biraš po id-u ili rednom broju. Korisnik tabove vidi numerirane 1, 2, 3… slijeva nadesno i u porukama ih zove @tab1, @tab2… ili "drugi tab". Ostali browser alati rade na aktivnom tabu, pa se prije čitanja prebaci na tab o kojem korisnik govori.':
    'Manage the browser panel tabs: list them (list), open a new tab (new, optionally with a URL), switch to (select) or close (close) a tab. Pick a tab by id or by number. The user sees tabs numbered 1, 2, 3… from left to right and refers to them in messages as @tab1, @tab2… or "the second tab". The other browser tools work on the active tab, so switch to the tab the user is talking about before reading it.',
  'Id taba (npr. "t3") ili redni broj kako ga korisnik vidi (npr. "2")': 'Tab id (e.g. "t3") or its number as the user sees it (e.g. "2")',
  'Nema taba "{key}"': 'No tab "{key}"',
  '(prazno)': '(empty)',
  'Tabovi (broj = kako ih korisnik vidi, * = aktivni):': 'Tabs (number = as the user sees them, * = active):',
  'Pričekaj zadani broj milisekundi ili dok se ne pojavi CSS selektor.': 'Wait for the given number of milliseconds or until a CSS selector appears.',
  'Gotovo.': 'Done.',
  '(snapshot elemenata nije uspio: {error})': '(element snapshot failed: {error})',
  '## Interaktivni elementi': '## Interactive elements',
  '(nema)': '(none)',
  '## Struktura stranice': '## Page structure',

  // browser.ts
  'Playwright nije pronašao stranicu browser panela': 'Playwright could not find the browser panel page',

  // index.ts
  'greška': 'error',
  'gotovo': 'done',
  'ima pitanje': 'has a question',
  'plan čeka pregled': 'plan awaits review',
  'čeka odobrenje ({tool})': 'awaits approval ({tool})',
  'MCP server {name} traži unos': 'MCP server {name} needs input',
  'Prikaži mymux': 'Show mymux',
  'Zatvori': 'Close',
  'Dokumenti': 'Documents',
  'Sve': 'All',
  '{n} čeka tebe': '{n} waiting for you',
  '{n} radi': '{n} working',

  // credentials.ts
  'Šifriranje lozinki nije dostupno na ovom računalu': 'Password encryption is not available on this computer',
  'Adresa mora biti https (http samo za localhost)': 'The address must be https (http only for localhost)',
  'Naziv smije imati slova, brojke, točku, crticu i podvlaku': 'The name may contain letters, digits, dots, hyphens and underscores',
  'Upiši korisničko ime i lozinku': 'Enter a username and password',
  'Claude se želi prijaviti kao {user}': 'Claude wants to sign in as {user}',
  'Račun: {name}': 'Account: {name}',
  'Stranica: {url}': 'Page: {url}',
  'Claude neće vidjeti lozinku, ali nakon prijave može raditi u tom računu sve što možeš i ti.': 'Claude will not see the password, but once signed in it can do anything in that account that you can.',
  'Odbij': 'Deny',
  'Dopusti jednom': 'Allow once',
  'Dopusti za ovaj razgovor': 'Allow for this conversation',
  'Račun "{name}" ne postoji. Pozovi browser_login bez računa za popis.': 'Account "{name}" does not exist. Call browser_login without an account for the list.',
  'Račun "{name}" vrijedi samo za {origin}. Trenutna stranica je druga, pa ništa nije upisano. Prvo otvori stranicu za prijavu tog računa.':
    'Account "{name}" is only valid for {origin}. The current page is a different one, so nothing was typed. Open the login page for that account first.',
  'Korisnik nije dopustio prijavu.': 'The user did not allow the sign-in.',
  'Na stranici nema polja za prijavu.': 'There are no login fields on the page.',
  'Stranica je preusmjerila prijavu na drugu domenu, pa lozinka nije upisana.': 'The page redirected the sign-in to another domain, so the password was not typed.',
  'Polje za lozinku se nije pojavilo, pa lozinka nije upisana.': 'The password field did not appear, so the password was not typed.',
  'Prijava je poslana. Stranica: {url}': 'Sign-in submitted. Page: {url}',
  'Polje za lozinku je i dalje na stranici, pa prijava vjerojatno nije uspjela (kriva lozinka, 2FA ili captcha). Stranica: {url}':
    'The password field is still on the page, so the sign-in probably failed (wrong password, 2FA or captcha). Page: {url}',
  'Prijava nije dovršena zbog greške na stranici.': 'The sign-in was not completed because of an error on the page.',

  // documents.ts
  'pojednostavljeni prikaz (tekst, tablice, slike, bilješke)': 'simplified view (text, tables, images, notes)',
  'Prezentacija nema slajdova.': 'The presentation has no slides.',

  // extras.ts
  'Mapa je izvan radne mape': 'The folder is outside the working folder',
  'Pravilo je prazno': 'The rule is empty',
  'Ova datoteka postavki se ne može uređivati iz aplikacije': 'This settings file cannot be edited from the app',
  'Datoteka postavki nije ispravan JSON; uredi je ručno': 'The settings file is not valid JSON; edit it by hand',

  // files.ts
  'Datoteka je prevelika za editor': 'The file is too large for the editor',
  'Datoteka nije tekstualna': 'The file is not a text file',

  // git.ts
  'Poruka commita je prazna': 'The commit message is empty',
  'Ime grane smije sadržavati slova, brojke, točku, crticu i kosu crtu': 'The branch name may contain letters, digits, dots, hyphens and slashes',

  // updater.ts
  'Verzija {version} je preuzeta i instalirat će se pri zatvaranju aplikacije.': 'Version {version} has been downloaded and will be installed when the app closes.',

  // shared/pie.ts, preload/page.ts
  'Odustani': 'Cancel',
  'Drži za brza pitanja': 'Hold for quick questions',
}
export default en
