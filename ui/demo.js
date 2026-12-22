window.previewData=()=>{
  const now=Math.floor(Date.now()/1000);
  const items=[
    ['Алексей Орлов','alex.orlov@example.com','Pro',78,62,8266,281160],
    ['Студия','studio@example.com','Plus',93,81,15800,406800],
    ['Личный','me@example.com','Plus',34,16,3451,106000],
    ['Проекты','dev@example.com','Team',0,48,1051,98800]
  ];
  return {
    prefs:{aliases:Object.fromEntries(items.map(([name],i)=>[String(i),name])),privacy:false,interval:5},
    rows:items.map(([,email,plan,left,week,t,u],i)=>({
      key:String(i),slot:i?'p'+i:'main',email,plan,workspace:'',updated:now,groups:[{name:'codex',windows:[
        {usedPercent:100-left,windowDurationMins:300,resetsAt:now+t},
        {usedPercent:100-week,windowDurationMins:10080,resetsAt:now+u}
      ]}]
    }))
  };
};
