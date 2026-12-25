// Finds settings, pages and actions by what people call them: with typing
// mistakes, parts of words, umlauts written either way, German or English.
const norm=t=>String(t).toLowerCase().replace(/ä/g,'ae').replace(/ö/g,'oe').replace(/ü/g,'ue').replace(/ß/g,'ss').normalize('NFD').replace(/[\u0300-\u036f]/g,'').replace(/[^a-z0-9]+/g,' ').trim();
// Different words for the same thing.
const SAME=[
['pilze','pilz','mushrooms','mushroom','shrooms'],
['toilette','klo','wc','toilet'],
['reittier','reittiere','mount','mounts','stall','stable','pferd','horse','kuh','cow','tiger','drache','dragon','greif','griffin'],
['sammelalbum','album','scrapbook','sammeln'],
['gilde','guild','clan'],
['tränke','trank','potions','potion','elixier'],
['gold','silber','silver','geld','money'],
['stadtwache','wache','city guard','guard duty','arbeiten'],
['dungeon','dungeons','verlies','verliese'],
['festung','fortress','burg'],
['unterwelt','underworld'],
['haustiere','haustier','pets','pet','tiere'],
['hexe','witch','kessel','cauldron','verzaubern','enchant'],
['arena manager','idle','runen','runes'],
['glücksrad','wheel','dr abawuwu'],
['edelsteine','edelstein','gems','gem','steine','sockel','socket'],
['schmied','blacksmith','zerlegen','dismantle'],
['ausrüstung','gear','equipment','items','rucksack','backpack','inventar','inventory'],
['training','attribute','attributes','stats','werte','skillpunkte','skill points'],
['laden','shop','store','kaufen','buy','händler','merchant'],
['account','accounts','anmelden','login','passwort','password','konto'],
['quests','quest','taverne','tavern'],
['bier','beer'],
['expeditionen','expedition','expeditions','taverne','tavern'],
['sprache','language','deutsch','german','englisch','english'],
['farben','colors','theme','dunkel','dark mode','hell','light mode'],
['ansicht','view','einfach','simple','erweitert','advanced','experte','expert'],
['protokoll','log','logs','verlauf','history'],
['tagesaufgaben','aufgaben','aufgabe','missionen','mission','missions','tasks','daily tasks','daily missions','daily quests','quests am tag'],
['belohnungen','rewards','kalender','calendar','truhen','chests','täglich','daily'],
['weltboss','world boss','katapult','catapult'],
['hellevator','höllenangriff','hell attack','aufzug'],
['turm','tower'],
['sanduhren','sanduhr','hourglasses','hourglass','sandglass','quicksand'],
['pausen','pause','pauses','delay','wartezeiten','schlafen','sleep'],
['starten','start','stoppen','stop','beenden'],
['preset','presets','vorlage','template','kopieren','copy'],
].map(g=>g.map(norm));
const SMALL=new Set(norm('der die das den dem ein eine für fur und oder im in am an zu von mit the a an for of and or to on with').split(' '));

// Wrong, missing, extra and swapped letters. Gives up above `most`.
const typos=(a,b,most)=>{
  if(Math.abs(a.length-b.length)>most)return most+1;
  let old=[],row=[...Array(b.length+1).keys()];
  for(let i=1;i<=a.length;i++){
    const next=[i];
    for(let j=1;j<=b.length;j++){
      next[j]=Math.min(row[j]+1,next[j-1]+1,row[j-1]+(a[i-1]!==b[j-1]));
      if(i>1&&j>1&&a[i-1]===b[j-2]&&a[i-2]===b[j-1])next[j]=Math.min(next[j],old[j-2]+1)}
    if(Math.min(...next)>most)return most+1;
    [old,row]=[row,next]}
  return row[b.length]};
// How well a typed word fits a word of the program, 0 to 10.
const fits=(q,w)=>{
  if(q===w)return 10;
  if(w.startsWith(q))return 8;
  if(q.length>2&&w.includes(q))return 6;
  const most=q.length<4?0:q.length<7?1:2;
  if(!most)return 0;
  const n=Math.min(typos(q,w,most),...[-1,0,1].filter(d=>q.length+d<w.length).map(d=>typos(q,w.slice(0,q.length+d),most)+.5));
  return n<=most+.5?5-n:0};

// `entry`: title, where (its page) and help, each a list of texts in both languages.
const prepared=entry=>{
  const texts=l=>l.map(norm),words=l=>[...new Set(l.join(' ').split(' '))].filter(Boolean);
  const same=l=>words(SAME.filter(g=>g.some(t=>l.some(x=>` ${x} `.includes(` ${t} `)))).flat());
  const title=texts(entry.title),where=texts(entry.where||[]),help=texts(entry.help||[]);
  return{...entry,names:title,fields:[[words(title),1],[same(title),.85],[words(where),.5],[same(where),.45],[words(help),.4]]}};
// Every typed word has to fit somewhere. The best ones come first.
const search=(list,text)=>{
  let q=norm(text).split(' ').filter(Boolean);
  const big=q.filter(w=>!SMALL.has(w));if(big.length)q=big;
  if(!q.length)return[];
  const score=e=>{let sum=0;for(const w of q){const best=Math.max(0,...e.fields.map(([ws,f])=>f*Math.max(0,...ws.map(x=>fits(w,x)))));if(best<1)return 0;sum+=best}return sum/q.length+(e.page?.5:0)+(e.names.includes(q.join(' '))?1:0)};
  const hits=list.map(e=>[score(e),e]).filter(x=>x[0]>0).sort((a,b)=>b[0]-a[0]);
  // Weak guesses only help if there is nothing better.
  const top=hits.length?hits[0][0]:0;
  return hits.filter(x=>x[0]>=top*.4).map(x=>x[1])};
if(typeof module!=='undefined')module.exports={norm,typos,fits,prepared,search};
