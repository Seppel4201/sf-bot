// The real page without a browser: the overview must show every character with bars.
// Runs from search.test.js.
const assert=require('assert'),fs=require('fs'),vm=require('vm'),path=require('path');
const read=f=>fs.readFileSync(path.join(__dirname,f),'utf8');
// Just enough of a document to build elements and read them again.
class El{
  constructor(tag){this.tagName=tag.toUpperCase();this.nodeName=this.tagName;this.nodeType=1;this.childNodes=[];this.attrs={};this.dataset={};this.className='';this.id='';this.style='';this.classList={add(){},remove(){},toggle(){}}}
  append(...k){for(const c of k)this.childNodes.push(c&&c.nodeType?c:{nodeType:3,data:String(c),textContent:String(c)})}
  replaceChildren(...k){this.childNodes=[];this.append(...k)}
  setAttribute(k,v){this.attrs[k]=String(v)} getAttribute(k){return this.attrs[k]} toggleAttribute(){} addEventListener(){}
  get lastChild(){return this.childNodes.at(-1)||new El('i')} get firstChild(){return this.childNodes[0]||new El('i')}
  get textContent(){return this._t!=null?this._t:this.childNodes.map(c=>c.textContent).join('')} set textContent(v){this._t=v}
  all(f){return this.childNodes.filter(c=>c.nodeType===1).flatMap(c=>[...(f(c)?[c]:[]),...c.all(f)])}
  querySelector(){return new El('i')} querySelectorAll(){return[]}}
function open(lang){
  const ids={},doc={createElement:t=>new El(t),createTextNode:t=>({nodeType:3,data:t,textContent:t}),getElementById:i=>ids[i]||=new El('div'),querySelector:()=>new El('div'),querySelectorAll:()=>[],addEventListener(){},documentElement:new El('html'),body:new El('body'),activeElement:null};
  const box=vm.createContext({document:doc,localStorage:{getItem:k=>k==='lang'?lang:null,setItem(){}},navigator:{language:lang,platform:''},location:{hash:'',search:''},history:{replaceState(){}},matchMedia:()=>({matches:false,addEventListener(){}}),addEventListener(){},setInterval(){},setTimeout(){},URLSearchParams,fetch:()=>new Promise(()=>{}),console});
  box.window=box;
  for(const id of[...read('index.html').matchAll(/ id="?([\w]+)"?/g)].map(m=>m[1]))box[id]=doc.getElementById(id);
  const js=read('index.html').match(/<script>([\s\S]*?)<\/script>/g).pop().replace(/<\/?script>/g,'').trim();
  vm.runInContext(read('lang.js'),box);vm.runInContext(read('search.js'),box);
  // The page keeps its names in a block, the test looks in from its end.
  assert(js.endsWith('}'));
  vm.runInContext(js.slice(0,-1)+';globalThis.overview=s=>{S=s;return h("div",{},control())};globalThis.alone=s=>{S=s;return alone_()}}',box);
  box.overview.alone=box.alone;return box.overview}
const min=n=>new Date(Date.now()+n*60000).toISOString();
const who=(id,tavern,lines={})=>({lines,silver:{Ann:1084e6,Bob:12345}[id],today:{steps:2,xp:3,silver:400},id,name:id,class:'Mage',level:9,server:'s1',account:'a',saved:min(0),settings:{autoplay:id!=='Cid'},tavern:{beer:0,beer_max:10,busy:null,...tavern}});
const lines={dungeons:{last:{name:'Light_MinesOfGloria',won:true,at:min(-60)},next:{name:'Shadow_ToxicTree',chance:.8,good:true},until:min(75)},
  legendary:{what:'runs',floor:5,life:86.9},arena:{done:3,of:10,until:min(4)},fortress:{building:null,gem:null,academy:min(72)},underworld:{building:null,machine:min(-1)}};
const state=(running,paused=[])=>({id:'Ann',state:null,running,plan:[],log:[],logins:{},events:[],config:{paused_accounts:paused,accounts:[{name:'a',type:'sf'},{name:'b',type:'sf'}],parallel:true,max_parallel:0},
  characters:[who('Bob',{thirst:6000}),who('Ann',{thirst:3600,beer:1,busy:{what:'Quest',start:min(-5),end:min(15)}},lines),who('Cid',{thirst:0,busy:{what:'Expedition',floor:4}})]});
const isOn=e=>e.checked===true||e.attrs.checked==='true'||e.attrs.checked==='';
const off=e=>e.disabled===true||e.attrs.disabled==='true'||e.attrs.disabled==='';
const width=e=>Math.round(parseFloat((e.style||e.attrs.style).match(/width:([\d.]+)%/)[1]));
for(const[lang,words]of[['de',['60 / 100 Min.','1 / 10 Bier',/noch 1[45]:\d\d/,'Etage 4 / 10','Zuletzt: Mines Of Gloria gewonnen',/Toxic Tree \(Schatten\) in 1:1[45]:\d\d/,'Etage 5 von 100 · 87 % Leben',/3 von 10 Kämpfen · nächster in [34]:\d\d/,/Akademie in 1:1[12]:\d\d/,'Zeitmaschine jetzt']],['en',['60 / 100 min','1 / 10 beers',/left: 1[45]:\d\d/,'Floor 4 / 10','Last: Mines Of Gloria won',/Toxic Tree \(Shadow\) in 1:1[45]:\d\d/,'Floor 5 of 100 · 87% life']]])
  for(const running of[null,{Ann:{until:null},Bob:{until:min(5),why:'quest'}}]){
    const page=open(lang)(state(running)),crowd=page.all(e=>e.id==='crowd')[0];
    assert(crowd,'the overview has no characters');
    const tiles=crowd.all(e=>/^tile /.test(e.className));
    assert.equal(tiles.length,3);
    const bars=tiles.map(t=>t.all(e=>e.className==='meter').map(m=>width(m.childNodes[0])));
    assert.deepEqual(bars,[[60,25],[100,0],[0,40]],'thirst and progress');
    for(const w of words)assert(w.test?w.test(crowd.textContent):crowd.textContent.includes(w),`${w}: ${crowd.textContent}`);
    // Nothing is said about what is locked or off.
    assert.equal(crowd.all(e=>e.nodeName==='DL').map(e=>e.childNodes.length).join(),'7,2,2');
    // The gold of each one, a dash if it is not known.
    assert.deepEqual(crowd.all(e=>e.attrs['data-key']==='gold').map(e=>e.childNodes[1].childNodes[0].textContent),lang==='de'?['10,84 Mio.','123,45','–']:['10.84 m','123.45','–']);
    assert(!crowd.all(e=>e.className==='warn').length,'a warning without a reason');
    // Nothing but the accounts comes before the characters.
    assert.equal(page.childNodes[0],crowd)}
// One switch per account, and it says the truth.
for(const[running,paused,on,word]of[[null,[],false,'steht'],[{Ann:{until:null}},[],true,'spielt'],[{},['a'],false,'pausiert'],[null,['a'],false,'pausiert']]){
  const page=open('de')(state(running,paused)),by=id=>page.all(e=>e.id===id)[0];
  assert.equal(isOn(by('acc_a')),on,word);assert(!by('acc_b'),'an account without characters');
  assert.equal(page.all(e=>e.className==='acc')[0].childNodes[1].textContent,word);
  assert.deepEqual(['Ann','Bob','Cid'].map(id=>isOn(by('play_'+id))),[true,true,false]);
  // Grey while the account is off, but still there to choose who plays.
  assert.deepEqual(['Ann','Bob','Cid'].map(id=>/idle/.test(by('play_'+id).className)),[!on,!on,false],word);
  assert(['Ann','Bob'].every(id=>!off(by('play_'+id))))}
// What blocks a character is red on its card.
for(const[lang,words]of[['de',['Hängt fest: ','Taverne macht kurz Pause: ','Rucksack voll: ','Quests gewählt','Festung: ausgelassen: Bogenschützen auf Stufe 135 verbessern (ein Gebäude']],['en',['Stuck: ','Tavern pauses for a moment: ','Backpack full: ','set to quests','Fortress: left out: Upgrade Archer to level 135 (Server']]]){
  const s=state({Ann:{until:null}});s.characters.find(c=>c.id==='Ann').blocked=[{what:'stuck',why:'Look at the arena'},{what:'area',module:'Tavern',why:'x'},{what:'backpack',sells:false},{what:'mode',offers:'Quests'},{what:'skip',module:'Fortress',why:'Upgrade Archer to level 135: Server responded with error: need higher building2'}];
  const page=open(lang)(s),red=e=>e.all(x=>/^warn/.test(x.className));
  const list=red(page.all(e=>e.id==='crowd')[0]).map(e=>e.textContent);assert.equal(list.length,5);
  words.forEach((w,i)=>assert(list[i].includes(w),`${w}: ${list[i]}`));
  // Everybody has a button to start over, but not while paused in a running bot.
  assert.deepEqual(['Ann','Bob','Cid','acc_a'].map(id=>off(page.all(e=>e.id==='again_'+id)[0])),[false,true,true,false])}
// An update is offered, its notes are only text.
{const s=state(null),show=u=>open('de')({...s,update:u}).all(e=>e.id==='update')[0];
  assert(!show(null));const u={version:'9.0.0',notes:'<b>neu</b>',page:'https://github.com/x',can_install:true,step:'new'};
  assert(show(u).textContent.includes('Update verfügbar: Version 9.0.0')&&show(u).textContent.includes('<b>neu</b>')&&show(u).textContent.includes('Jetzt aktualisieren'));
  assert(show({...u,step:'ready'}).textContent.includes('Neu starten'));
  assert(show({...u,can_install:false}).textContent.includes('keine fertige Datei'))}
// The switches for playing without a click: one for the computer, one per account.
for(const lang of['de','en']){const show=(autostart,auto,logins={})=>{const s=state(null);return open(lang).alone({...s,autostart,logins,config:{...s.config,auto_accounts:auto}})};
  const at=(p,id)=>p.all(e=>e.id===id)[0],p=show(false,['b'],{a:{state:'out'}});
  assert.deepEqual(['autostart','auto_a','auto_b'].map(id=>isOn(at(p,id))),[false,false,true]);
  assert.deepEqual(['autostart','auto_a','auto_b'].map(id=>off(at(p,id))),[false,true,false]);
  assert(p.textContent.includes(lang==='de'?'schalte auch „Mit dem Computer starten“ ein':'also switch on “Start with the computer”'));
  assert(show(true,[]).textContent.includes(lang==='de'?'ohne Auto-Login spielt noch kein Account':'without auto login no account plays'));
  assert(lang==='de'||!/[äöüß]|Loggt|Accounts ohne/.test(p.textContent),p.textContent)}
console.log('page: overview with bars ok');
