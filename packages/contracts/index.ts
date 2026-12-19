export type Interface = { name:string,ip:string,prefix:number };
export type Monitor = { id:string,name:string };
export type Snapshot = { status:'idle'|'listening'|'connecting'|'connected'|'error',remote:string|null,error:string|null,muted:boolean,sharing:boolean,receiving:boolean,stats:string[] };
