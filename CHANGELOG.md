# Changelog

The release takes its text from here, see [docs/RELEASING.md](docs/RELEASING.md).

## Unreleased

**Deutsch**

- Tagesaufgaben: Der Bot würfelt jetzt so oft, wie die Aufgabe verlangt. Bisher hörte er nach 15 Würfen am Tag auf, das reichte nicht für 10 Spiele
- Tagesaufgaben: Nach einem fertigen Würfelspiel warf der Bot dieselben Würfel noch einmal und legte deshalb alle Aufgaben für 30 Minuten still, auch die Kämpfe. Oft startete dann die Stadtwache und blockierte sie weiter
- Glücksrad: Mit dem verbesserten Rad dreht der Bot jetzt auch für Glücksmünzen und Pilze. Bisher ging dort nur der Gratis-Dreh
- Kämpfe ohne Epics: Der Bot bleibt jetzt bei der Aufgabe, für die er sich auszieht. Bisher wechselte er kurz vor Schluss zum Kampf ohne Waffe, und der Sieg zählte nur dafür
- Legendary Dungeon: Nach Etage 100 beginnt der Bot sofort einen neuen Lauf, solange das Event neue Läufe erlaubt. Bisher blieb er beim fertigen Lauf stehen. Noch nicht im echten Spiel getestet
- Nach Login-Problemen loggt sich der Bot jetzt bei jedem Account immer wieder neu ein, solange er läuft, nicht mehr nur mit Auto-Login. Ohne Internet versucht er es alle 15 Minuten, bei Serverproblemen spätestens nach einer Stunde, sonst spätestens nach 4 Stunden. Nur bei falschem Passwort hört er nach 3 Versuchen auf
- Eine Störung beim Laden der Charaktere zählt nicht mehr als falsches Passwort
- Der Knopf ↻ versucht den Login sofort noch einmal, statt auf den nächsten Versuch zu warten

**English**

- Daily tasks: the bot now plays dice as often as the task wants. So far it stopped after 15 throws a day, too few for 10 games
- Daily tasks: after a finished dice game the bot threw the same dice again, and because of that rested all tasks for 30 minutes, also the fights. Often the city guard started then and kept them blocked
- Wheel: with the upgraded wheel the bot now also spins for lucky coins and mushrooms. So far only the free spin worked there
- Fights without epics: the bot now stays with the task it takes the gear off for. So far it changed to the fight without a weapon just before the end, and the win counted only for that one
- Legendary Dungeon: after floor 100 the bot starts a new run right away, as long as the event allows new runs. So far it stayed at the finished one. Not tested in the real game yet
- After login trouble the bot now keeps logging in again for every account while it runs, no longer only with auto login. Without internet it tries every 15 minutes, with server trouble after an hour at most, otherwise after 4 hours at most. Only a wrong password stops it after 3 tries
- Trouble while loading the characters no longer counts as a wrong password
- The ↻ button tries the login again right away instead of waiting for the next try

## 0.4.1

**Deutsch**

- Rucksack: Der Bot hält jetzt Plätze frei, am Anfang fünf. Solange genug Platz ist, warten überflüssige Items auf Kessel, Toilette und Schmied, denn der Kessel zahlt doppelt so viel wie der Laden. Wird es eng, verkauft er sie. Reicht das nicht, gehen auch Tränke, die dein Charakter nicht trinkt, Steine, die schwächer sind als alle eingesetzten, und Items für Begleiter. Epische Items gehen nur, wenn du das auf der Seite „Ausrüstung“ ankreuzt
- Für jeden Begleiter bleibt pro Platz nur noch das beste Item liegen
- Hexentanz: Der Bot erkennt das Event und wirft dann jedes überflüssige Item in den Kessel, zuerst die ohne Sockel. Noch nicht im echten Spiel getestet
- Die Seite „Ausrüstung“ zeigt zu jedem Item im Rucksack, warum es noch da ist, und die Warnung „Rucksack voll“ sagt, was drin liegt

**English**

- Backpack: the bot now keeps places free, five at first. While there is enough room, spare items wait for the cauldron, the toilet and the blacksmith, because the cauldron pays twice as much as the shop. When it gets tight, they are sold. If that is not enough, potions your character does not drink, gems that are weaker than all the ones in use and items for companions go too. Epic items only go if you tick that on the page "Gear"
- Only the best item for each place of a companion is kept
- Witches' Dance: the bot sees the event and then throws every spare item into the cauldron, those without a socket first. Not tested in the real game yet
- The page "Gear" shows for each item in the backpack why it is still there, and the warning "Backpack full" says what is in it

## 0.4.0

**Deutsch**

- Neue Seite „Tagesaufgaben“: Der Bot erledigt offene Tages- und Event-Aufgaben, die bisher liegen blieben. Er gewinnt Kämpfe in der Ehrenhalle, auch mit bloßen Händen, ohne Brustpanzer, ohne Epics oder ganz ohne Ausrüstung, gegen eine bestimmte Klasse oder gegen höher Platzierte. Danach legt er alles sofort wieder an. Außerdem steigert er verlangte Attribute, kauft im Laden, würfelt gratis und wählt Quests im verlangten Gebiet. Waffe ablegen, gewinnen und wieder anlegen lief im echten Spiel. Noch nicht getestet: mehrere Teile auf einmal ablegen, Würfeln und Drehen mit Glücksmünzen
- Aufgaben am Glücksrad: erst der Gratis-Dreh, dann Glücksmünzen. Ob und wie viele Pilze der Bot für Aufgaben ausgeben darf, wählst du auf der Seite. Am Anfang sind es keine
- Die Seite zeigt zu jeder Aufgabe, wer sie erledigt: der Bot, ein anderer Bereich oder nur du selbst

**English**

- New page "Daily tasks": the bot does open daily and event tasks that nobody did so far. It wins fights in the Hall of Fame, also with bare hands, without a chest plate, without epics or without any gear, against a certain class or against higher ranked players. Everything goes back on right after the fight. It also raises the attributes a task asks for, buys in the shop, throws the free dice and picks quests in the right place. Taking the weapon off, winning and putting it back on ran in the real game. Not tested yet: taking off several items at once, the dice and spinning for lucky coins
- Tasks at the wheel: first the free spin, then lucky coins. You choose on the page if the bot may spend mushrooms on tasks, and how many. At first it is none
- The page shows who does each task: the bot, another area or only you

## 0.3.2

**Deutsch**

- Übersicht: alle Charaktere, laufende Events und Bereiche stehen jetzt dicht beieinander statt über sechs Bildschirme verteilt. Ein Klick auf den Namen öffnet den Charakter, darunter wechselst du zwischen „Bereiche“, „Heute und Werte“ und „Zuletzt passiert“
- „Bot starten“ und „Bot stoppen“ stehen oben in der Leiste und sind auf jeder Seite da
- Einstellungen stehen bei genug Platz in zwei Spalten, lange Reihenfolgen nebeneinander, Klassen-Presets sind nach Bereichen eingeklappt
- Update: Der Neustart nach dem Einbauen klappt jetzt auch unter Windows. Bisher meldete die neue Version, eine andere sei noch offen, obwohl die alte schon beendet war
- Skillen: Die Punkte folgen jetzt ohne Pause aufeinander, so schnell der Server antwortet. Bremst der Server, macht der Bot langsamer weiter. Bisher wartete der Bot nach jedem Punkt und schrieb alles auf die Festplatte, das macht er jetzt einmal pro Sekunde
- Übersicht: Die Schalter der Charaktere sind grau, solange ihr Account aus ist. Orange heißt jetzt: Der Account ist an und der Charakter spielt mit

**English**

- Overview: all characters, running events and areas now sit close together instead of spreading over six screens. A click on the name opens the character, below it you switch between "Areas", "Today and stats" and "What happened last"
- "Start bot" and "Stop bot" are in the bar at the top, on every page
- Settings use two columns if there is room, long orders run side by side, class presets are folded by area
- Update: the restart after an update now works on Windows too. Until now the new version said that another one was still open, although the old one had already ended
- Training: the points now follow each other without a pause, as fast as the server answers. If the server slows down, the bot goes on slower. Until now the bot waited after every point and wrote everything to the disk, now it does that once a second
- Overview: the switches of the characters are grey while their account is off. Orange now means that the account is on and the character plays

## 0.3.1

**Deutsch**

- Legendary Dungeon: Die Räume hinter den Türen mit mittleren und schweren Monstern hielt der Bot für unbekannt und blieb darin stecken. Jetzt kämpft oder flieht er dort wie in jedem anderen Monsterraum
- Legendary Dungeon: Wird aus einem Skelett oder einer Truhe ein Monster, erkennt der Bot das und kämpft oder flieht, statt stecken zu bleiben
- Legendary Dungeon: Bleibt ein Schritt in einem Raum ohne Wirkung, versucht der Bot die anderen Wege hinaus, bevor er den Bereich pausiert

**English**

- Legendary Dungeon: the bot took the rooms behind the doors with medium and hard monsters for unknown ones and got stuck there. Now it fights or flees like in any other room with a monster
- Legendary Dungeon: if a skeleton or a chest turns into a monster, the bot notices and fights or flees instead of getting stuck
- Legendary Dungeon: if a step in a room has no effect, the bot tries the other ways out before it pauses the area

## 0.3.0

**Deutsch**

- Autostart: Auf Wunsch startet der Bot mit dem Computer, ohne Fenster. Der Schalter ist unter Einstellungen > Accounts
- Auto-Login pro Account: Diese Accounts loggen sich beim Programmstart ein und spielen ohne Klick. Bei Verbindungs- oder Serverproblemen versucht der Bot es immer wieder, statt den Account auszuschalten
- Antwortet der Passwortspeicher des Systems nicht, gilt der Account nicht mehr als abgemeldet. Der Bot versucht es später noch einmal

**English**

- Autostart: the bot starts with the computer if you want, without a window. The switch is under Settings > Accounts
- Auto login per account: these accounts log in when the program starts and play without a click. If the connection or the server has trouble, the bot keeps trying instead of switching the account off
- If the password store of the system does not answer, the account no longer counts as logged out. The bot tries again later

## 0.2.3

**Deutsch**

- Dungeons: Ein durchgespieltes Dämonenportal (50 von 50) hält die Dungeons nicht mehr auf. Lehnt der Server einen Dungeon ab, kommt der nächstbeste dran
- Geht eine Antwort des Servers verloren, wartet der Bot kurz und versucht es bis zu dreimal neu, statt den Bereich zu pausieren
- Meldet der Server, dass die Sitzung beendet wurde, macht der Bot Platz und zeigt „Andere Anmeldung aktiv“

**English**

- Dungeons: a finished demon portal (50 of 50) no longer holds up the dungeons. If the server refuses a dungeon, the next best one gets its turn
- If an answer of the server gets lost, the bot waits a moment and tries again up to three times instead of pausing the area
- If the server says that the session has ended, the bot gives way and shows "another login is active"

## 0.2.2

**Deutsch**

- Festung: Einheiten werden erst verbessert, wenn die Schmiede hoch genug ist. Lehnt der Server einen Schritt ab, lässt der Bot nur diesen aus und macht weiter
- Legendary Dungeon: Nach einem Endgegner ohne bekannten Edelstein geht es weiter. Unbekannte Räume und Begegnungen verlässt der Bot
- Kein Bereich bleibt nach einem Fehler mehr für den ganzen Tag aus. Er pausiert 30 Minuten und versucht es dann wieder
- Ein einzelner ausgelassener Schritt steht gelb in der Übersicht

**English**

- Fortress: units are only upgraded once the smithy is high enough. If the server refuses a step, the bot leaves out just that one and goes on
- Legendary Dungeon: the run goes on after a boss without a known gem. The bot leaves unknown rooms and encounters
- No area stays off for the whole day after an error. It pauses for 30 minutes and tries again
- A single step that is left out is shown in yellow on the overview

## 0.2.1

**Deutsch**

- Expeditionen gehen weiter, wenn eine Begegnung auftaucht, die der Bot nicht kennt. Bisher blieb die Taverne dann für den Rest des Tages aus
- Die Arena sieht dieselben Gegner nicht mehr ständig neu an. Ist niemand schlagbar, pausiert sie 30 Minuten, Dungeons ebenso
- Rote Warnung auf der Übersicht, wenn etwas blockiert ist, zum Beispiel bei vollem Rucksack
- Knopf „Neu laden“ je Charakter und Account: meldet neu an und spielt weiter, Einstellungen bleiben
- Schleifen erkennt der Bot selbst: Er lädt den Charakter einmal neu und pausiert ihn, wenn das nicht hilft

**English**

- Expeditions go on when an encounter shows up that the bot does not know. Before, the tavern stayed off for the rest of the day
- The arena no longer looks at the same opponents all the time. If nobody can be beaten, it rests for 30 minutes, and so do the dungeons
- A red warning on the overview when something is blocked, for example by a full backpack
- A "Reload" button for each character and account: logs in again and goes on, settings stay
- The bot notices loops by itself: it reloads the character once and pauses it if that does not help

## 0.2.0

**Deutsch** – die erste veröffentlichte Version

- Eigenes Fenster für Windows, macOS und Linux, auf Deutsch und Englisch, hell und dunkel
- Mehrere Accounts und Charaktere spielen gleichzeitig, jeder mit eigenen Einstellungen
- Schalter je Account und je Charakter: starten und pausieren, während der Bot läuft
- Kompakte Übersicht: Abenteuerlust, letzter und nächster Dungeon, Legendary Dungeon, Arena, Festung, Unterwelt, aktuelles Gold und mehr, mit laufenden Timern
- Alle 13 Klassen mit passenden Vorgaben für Training, Ausrüstung und Tränke
- Quests, Expeditionen, Stadtwache, Arena, Dungeons, Turm, Haustiere, Gilde, Festung, Unterwelt, Arena-Manager
- Laufende Events zuerst: Legendary Dungeon mit Statistik über jedes Leben, Hellevator, Weltboss
- Sammelalbum: sucht schlagbare Gegner mit fehlenden Gegenständen
- Skillen so schnell wie beim Gedrückthalten im Spiel
- Pilze gibt der Bot nur aus, wenn du es einstellst
- Updater: zeigt neue Versionen an und baut sie nach einem Klick ein

Bereiche mit dem Zeichen „experimentell“ liefen noch nicht oder nur teilweise im echten Spiel. Bots verstoßen sehr wahrscheinlich gegen die Spielregeln, dein Account kann gesperrt werden.

**English** – the first published version

- A window of its own for Windows, macOS and Linux, in German and English, light and dark
- Several accounts and characters play at the same time, each with its own settings
- A switch for each account and character: start and pause while the bot runs
- Compact overview: thirst for adventure, last and next dungeon, Legendary Dungeon, arena, fortress, underworld, current gold and more, with running timers
- All 13 classes with fitting presets for training, equipment and potions
- Quests, expeditions, city guard, arena, dungeons, tower, pets, guild, fortress, underworld, arena manager
- Running events first: Legendary Dungeon with statistics about every life, Hellevator, world boss
- Scrapbook: looks for opponents you can beat who wear missing items
- Trains as fast as holding the button in the game
- Spends mushrooms only if you choose so
- Updater: shows new versions and installs them after a click

Areas marked "experimental" did not run in the real game yet, or only in part. Bots most likely break the terms of the game, your account can be banned.
