// node src/gui/search.test.js
const assert=require('assert'),{norm,typos,prepared,search}=require('./search.js');
const e=(id,title,where,help=[],page)=>prepared({id,title,where,help,page});
const list=[
 e('mushrooms',['Pilze','Mushrooms'],[],[],true),
 e('toilet',['Arkane Toilette','Arcane toilet'],[],[],true),
 e('mount',['Reittier','Mount'],[],[],true),
 e('scrapbook',['Sammelalbum','Scrapbook'],[],[],true),
 e('guild',['Gilde','Guild'],[],[],true),
 e('potions',['Tränke','Potions'],[],[],true),
 e('idle',['Arena-Manager','Arena manager'],[],[],true),
 e('arena',['Arena','Arena'],[],[],true),
 e('hellevator',['Hellevator','Hellevator'],[],[],true),
 e('theme',['Farben','Colors'],[]),
 e('mount_renew',['Vorher verlängern (Stunden)','Renew before the end (hours)'],['Reittier','Mount'],['0 heißt erst, wenn es abgelaufen ist']),
 e('reserve',['Gold-Reserve (Anteil)','Gold reserve (share)'],['Laden','Shop']),
 e('beer',['Bier kaufen','Buy beer'],['Pilze','Mushrooms']),
 e('min_chance',['Nur kämpfen ab Siegchance','Only fight from this chance'],['Arena','Arena']),
];
const first=t=>(search(list,t)[0]||{}).id,all=t=>search(list,t).map(x=>x.id);
assert.equal(norm('Tränke & Größe'),'traenke groesse');
assert.equal(typos('gidle','gilde',2),1);
assert.equal(typos('abc','xyz',1),2);
const cases={
 // either language, and what people say
 Pilze:'mushrooms',shrooms:'mushrooms',Mushrooms:'mushrooms',Klo:'toilet',toilet:'toilet','arcane toilet':'toilet',
 Mount:'mount',Pferd:'mount',Album:'scrapbook',Scrapbook:'scrapbook',guild:'guild',potions:'potions',silber:'reserve','dark mode':'theme',runen:'idle',
 // umlauts
 'Tränke':'potions',Traenke:'potions',Tranke:'potions',
 // mistakes and parts
 Gidle:'guild',Samelalbum:'scrapbook',Reitier:'mount',Hellevater:'hellevator',Toilete:'toilet',potoins:'potions',sammel:'scrapbook',verlaeng:'mount_renew',
 // several words, also from the page the setting is on
 'reittier verlängern':'mount_renew','arena siegchance':'min_chance','beer mushrooms':'beer','Reserve für Gold':'reserve',arena:'arena'};
for(const[q,id]of Object.entries(cases))assert.equal(first(q),id,`${q}: ${all(q)}`);
assert.deepEqual(all(''),[]);assert.deepEqual(all('xyzzyq'),[]);assert.deepEqual(all('  für '),[]);
assert(!all('hell').includes('mount'));
console.log('search: '+Object.keys(cases).length+' cases ok');
require('./page.test.js');
