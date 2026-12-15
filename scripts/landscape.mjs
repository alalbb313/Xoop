// Evening light. Run with Node after npm install --prefix .local/landscape sharp@0.35.6
import sharp from '../.local/landscape/node_modules/sharp/dist/index.cjs'
import { fileURLToPath } from 'node:url'

const W = 450, H = 620, scale = 3, width = W * scale, height = H * scale
const sun = [324, 161], horizon = 344
let seed = 120577
const random = () => (seed = Math.imul(1664525, seed) + 1013904223 >>> 0) / 4294967296
const range = (a,b) => a + random() * (b-a)
const clamp = t => Math.max(0, Math.min(1, t))
const fix = n => +n.toFixed(2)
const xy = (x,y) => fix(x) + ',' + fix(y)
const table = Array.from({length:4096}, () => range(-1,1))
function noise(x) {
  const i = Math.floor(x), t = x-i
  return table[i&4095] + (table[(i+1)&4095]-table[i&4095])*t*t*(3-2*t)
}

let defs = '', scene = '', sequence = 0
function gradient(tag, attrs, colors) {
  const id = 'a' + sequence++
  defs += '<' + tag + 'Gradient gradientUnits="userSpaceOnUse" id="' + id + '" ' + attrs + '>' +
    colors.map(([t,c,a=1])=>'<stop offset="'+t+'" stop-color="'+c+'" stop-opacity="'+a+'"/>').join('') +
    '</' + tag + 'Gradient>'
  return 'url(#' + id + ')'
}
const vertical = (y1,y2,colors) => gradient('linear','x1="0" x2="0" y1="'+y1+'" y2="'+y2+'"', colors)
const radial = (x,y,r,colors) => gradient('radial','cx="'+x+'" cy="'+y+'" r="'+r+'"',colors)
const path = (d,fill,a=1) => { scene += '<path d="'+d+'" fill="'+fill+'" opacity="'+fix(a)+'"/>' }
const rect = (y,bottom,fill,a=1) => path('M0 '+y+'H450V'+bottom+'H0Z',fill,a)
const ellipse = (x,y,rx,ry,c,a=1) => {
  scene += '<ellipse cx="'+fix(x)+'" cy="'+fix(y)+'" rx="'+fix(rx)+'" ry="'+fix(ry)+'" fill="'+c+'" opacity="'+fix(a)+'"/>'
}
function raster() {
  const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="'+width+'" height="'+height+'" viewBox="0 0 450 620"><defs>'+defs+'</defs>'+scene+'</svg>'
  scene = ''; defs = ''
  return sharp(Buffer.from(svg))
}

rect(0,620,vertical(0,252,[[0,'#4261b4'],[.24,'#7f83ce'],[.46,'#c592cf'],[.66,'#ffb4a1'],[.88,'#ffdfa8'],[1,'#ffebc4']]))
rect(0,350,radial(...sun,219,[[0,'#fffba6'],[.26,'#ffba61',.8],[.63,'#ff8b6a',.27],[1,'#fd90b8',0]]))

// Feathered, wind-swept clouds.
function cloud(x,y,w,h,slope,tint,opacity) {
  const k = random()*500
  const ridge = t => y + slope*(t-.5)*w + h*(.19*noise(k+t*3) + .07*noise(k+t*17))
  let outline = 'M'+xy(x, ridge(0))
  for (let i=0;i<=150;i++) {
    const t=i/150
    const weight = Math.sin(Math.PI*t)*(.48+.32*noise(k+t*7)+.18*noise(k+t*21)+range(-.06,.06))
    outline += 'L'+xy(x+w*t, ridge(t)-h*weight)
  }
  for (let i=150;i>=0;i--) {
    const t=i/150
    outline += 'L'+xy(x+w*t, ridge(t)+Math.sin(Math.PI*t)*h*(.12+.16*noise(k+t*11)))
  }
  path(outline+'Z',tint,opacity)
  for(let i=0;i<36;i++) {
    const t=random(), xx=x+t*w, yy=ridge(t)+range(-.18,.5)*h, ww=w*range(.03,.46), hh=h*range(.005,.098)
    path('M'+xy(xx-ww*.45,yy-slope*ww*.45)+'q'+xy(ww*.4,slope*ww*.4+hh*1.6)+' '+xy(ww,slope*ww)+'q'+xy(-ww*.6,-slope*ww*.6+hh)+' '+xy(-ww,-slope*ww), '#ffe7b0',opacity*range(.24,.91))
  }
}
cloud(-40,49,260,17,.19,'#ffced2',.46)
cloud(-66,62,215,19,.17,'#ed92a2',.68)
cloud(-18,70,200,7,.13,'#ffcc9a',.8)
cloud(112,91,155,4,.09,'#ffddbe',.85)
cloud(230,77,319,11,-.23,'#feb291',.69)
cloud(326,80,180,13,-.23,'#ffa88f',.75)
cloud(382,87,140,12,-.2,'#ffd3a0',.79)
cloud(-25,119,132,9,.045,'#ffb391',.75)
cloud(83,126,126,6,.035,'#ffdaa0',.9)
for(let i=0;i<22;i++) {
  const x = range(-70,475), y = range(128,217)
  if (Math.abs(x-296)<52 && y<178) continue
  cloud(x,y,range(40,128),range(1,6),.04-x*.00023,'#ffde9e',range(.4,.8))
}

rect(0,300,radial(...sun,103,[[0,'#ffffcd'],[.22,'#ffea85',.75],[.56,'#ffcd72',.38],[1,'#ffac69',0]]))


// Irregular contours with a few art-directed summits.
function contour(points, rough, pitch=.7) {
  const out=[], k=range(0,1000)
  for (let i=1;i<points.length;i++) {
    const [x0,y0]=points[i-1], [x1,y1]=points[i]
    const n=Math.ceil((x1-x0)/pitch)
    for (let j=0;j<n;j++) {
      const t=j/n, x=x0+(x1-x0)*t
      const d=(noise(k+x/12)*.48+noise(k+x/4)*.26+noise(k+x/1.7)*.14+range(-.09,.09))
      out.push([x,y0+(y1-y0)*t+rough*d*Math.pow(Math.sin(Math.PI*t),.35)])
    }
  }
  return out.concat([points.at(-1)])
}
const join = points => points.map(([x,y])=>xy(x,y)).join('L')
function ridge(points,rough,tint,light) {
  const line=contour(points,rough)
  path('M'+join(line)+'V360H-10Z',tint)
  if(!light) return
  // Sunlit facets under broken rock ledges.
  for(let i=1;i<line.length-10;i+=2) {
    const [x,y] = line[i], [u,v] = line[i+9]
    const sign = x < sun[0] ? 1 : -1
    const amount = (v-y)*sign/(u-x)
    if(amount < .17 || random()<.25) continue
    const len = range(3,11)*Math.min(amount,1.3)
    const foot = [x-sign*len*range(.12,1.7),y+len*range(1.05,2.38)]
    path('M'+join(line.slice(i,i+10))+'L'+xy(...foot)+'Z',light,range(.045,.22))
  }
}
ridge([[-5,181],[68,218],[125,189],[148,203],[197,177],[215,192],[231,186],[260,207],[278,201],[313,221],[374,195],[390,198],[442,163],[451,177]],14,'#dc91a2','#ffddb1')
ridge([[-5,184],[16,171],[53,198],[86,152],[94,161],[121,132],[140,157],[155,163],[167,183],[180,175],[224,209],[263,230],[308,247],[378,219],[414,196],[427,203],[457,175]],15,
  vertical(130,271,[[0,'#7662a7'],[.35,'#9b73b2'],[1,'#ffbfaa']]),'#ffceaa')
path('M121 132L140 157L155 163L167 183L143 168L149 184L132 166L124 151L116 159L121 142L115 148Z','#ffc1a8',.8)
path('M86 152L94 161L91 170L87 164L75 174Z','#ffbab1',.84)
rect(0,350,radial(...sun,184,[[0,'#ffdc81',.8],[.48,'#ffc177',.43],[1,'#ff9b84',0]]))
ridge([[-5,156],[29,171],[64,211],[90,200],[125,223],[156,214],[195,241],[206,238],[278,269],[313,264],[349,247],[371,220],[419,206],[451,193]],12,
  vertical(155,294,[[0,'#535598'],[.49,'#8366a8'],[1,'#f1a9ad']]),'#f7a7ac')
ridge([[-5,181],[52,218],[104,243],[153,250],[192,272],[230,278],[276,300],[342,278],[402,247],[455,207]],9,
  vertical(210,315,[[0,'#4b5491'],[.5,'#735d9f'],[1,'#d58ea8']]))
rect(218,360,vertical(218,335,[[0,'#ffae8c',0],[.85,'#ffc498',.53],[1,'#ffdc98',.72]]))
for (let i=0;i<13;i++) cloud(range(-100,380),range(255,331),range(80,230),range(1,6),range(-.03,.03),'#ffd9b6',.18)

function pine(x,y,h,color,detail=false) {
  const w=h*range(.085,.17), top=y-h, leaning=range(-.044,.044)*h
  const count=detail?Math.floor(h*.22)+15:6
  let d='M'+xy(x+leaning,top)
  for (const sign of [-1,1]) {
    const a=sign<0?1:count, b=sign<0?count:1
    for(let i=a;sign<0?i<=b:i>=b;i-=sign) {
      const t=(i+range(-.3,.3))/count, len=Math.pow(t,.68)*w*range(.53,1.14)*sign
      const dx=x+(1-t)*leaning, yy=top+.95*h*t
      const tip=yy+Math.abs(len)*range(.12,.58)
      const branch=[[dx+len*.25,yy-h*.07],[dx+len*.7,yy],[dx+len,tip],[dx+len*.35,yy+h*.035]]
      if(detail) {
        branch.splice(1,0,[dx+len*.71,yy-h*.027],[dx+len*.56,yy-h*.024])
        branch.splice(4,0,[dx+len*1.07,tip-h*.021],[dx+len*.85,tip-h*.005])
        branch.splice(-1,0,[dx+len*.68,tip-h*.01],[dx+len*.78,tip+h*.01])
      }
      d+='L'+join(sign<0?branch:branch.reverse())
    }
    if(sign<0) d+='L'+xy(x-w*.07,y+h*.02)+'L'+xy(x+w*.07,y+h*.02)
  }
  path(d+'Z',color)
}

function forest(points,rough,h,fill,bottom=354) {
  const line=contour(points,rough,Math.max(h*.072,.5))
  path('M'+join(line)+'V'+bottom+'H'+points[0][0]+'Z',fill)
  for (const [x,y] of line) {
    pine(x,y+1,h*range(.27,1.12),fill)
  }
}

forest([[-4,211],[78,249],[120,254],[198,289],[246,295],[287,316],[319,302],[358,280],[421,258],[455,232]],7,3.8,vertical(220,332,[[0,'#35488a'],[.6,'#64599c'],[1,'#d595b2']]))
forest([[-5,246],[64,262],[140,294],[186,296],[238,320],[297,335],[363,315],[419,281],[455,265]],8,6,vertical(255,345,[[0,'#344582'],[.54,'#595499'],[1,'#ae88b4']]))
rect(0,354,radial(304,275,166,[[0,'#ffd795',.64],[.58,'#ffb988',.27],[1,'#ffaf97',0]]))
ellipse(...sun,17.5,17.5,'#fffedb')
cloud(259,177,73,1.5,-.012,'#ffcf84',.81)
rect(303,354,vertical(303,345,[[0,'#ffc6a5',0],[1,'#ffcba8',.57]]))
forest([[-4,269],[65,276],[101,299],[167,315],[208,333],[276,345],[316,338],[356,330],[392,310],[456,290]],5,6.6,vertical(270,349,[[0,'#223b73'],[.58,'#43518d'],[1,'#987dab']]))
rect(322,354,vertical(322,346,[[0,'#ffccad',0],[1,'#ffcba8',.44]]))

// A few swifts crossing the light.
for (const [x,y,s] of [[225,140,1],[212,142,.76],[197,137,.52],[187,140,.42],[201,146,.49]]) {
  path('M'+xy(x-5*s,y-s)+'q'+xy(3*s,-.6*s)+' '+xy(5*s,s)+'q'+xy(1.3*s,-2*s)+' '+xy(4.5*s,-2.5*s)+'q'+xy(-3*s,s)+' '+xy(-4.5*s,4*s)+'Z','#633d69',.9)
}

const skyline = await raster().removeAlpha().raw().toBuffer()
const water = Buffer.from(skyline)
for(let y=horizon*scale;y<height;y++) {
  const dist=y/scale-horizon, t=dist/(H-horizon)
  const long = noise(y/7)*t*5+noise(y/2.5)*t*6, small=noise(y*1.1)*12
  for(let x=0;x<width;x++) {
    const wave=small + long + 6*noise(y*4+x/74)+range(-1.7,1.7)
    const ry=Math.round((horizon-dist*.86+(wave*.77+10*t)*(.2+t))*scale)
    const rx=Math.round(x+(wave+long)*(.1+t)*scale)
    const source=(Math.max(0,ry)*width+Math.min(width-1,Math.max(0,rx)))*3
    const dest=(y*width+x)*3
    const opacity=.12+.48*t
    for(let c=0;c<3;c++) {
      const shade = c===0?68:c===1?101:176
      water[dest+c]=Math.min(255,skyline[source+c]*(1-opacity)+shade*opacity+wave*.46)
    }
  }
}

rect(344,620,vertical(344,620,[[0,'#ffd7bc',.69],[.24,'#edb6ca',.35],[.53,'#796ab3',.24],[1,'#253773',.94]]))
rect(344,620,radial(315,382,162,[[0,'#ffe398',.8],[.54,'#ffb085',.58],[1,'#ff9b83',0]]))
function stroke(x,y,w,h,tint,op) {
  path('M'+xy(x-w/2,y)+'l'+xy(w*.37,-h*.5)+' '+xy(w*.63,h*.41)+' '+xy(-.4*w,h*.5)+'Z',tint,op)
}
for(let i=0;i<4700;i++) {
  const t=Math.pow(random(),1.7), x=range(0,W), y=horizon+(H-horizon)*t
  stroke(x,y,range(1,24)*(t+.34),range(.18,.75)*(t+1),
    random()<.48?'#52468d':'#fff3da',range(.07,.37))
}
for(let i=0;i<1550;i++) {
  const t=Math.pow(random(),1.74), x=sun[0]+(random()+random()+random()-1.5)*(12+t*100)
  stroke(x,horizon+181*t,range(2,18)*(t+.55),range(.21,.89)*(t+1),
    random()<.7?'#fffabc':'#ffb869',range(.4,.96)*(1-t*.8))
}

// Low forested shores and their broken reflections.
function shore(points,height,color,mirror) {
  const bottom=points.at(-1)[1]
  path('M'+join(points)+'V'+bottom+'H'+points[0][0]+'Z',color)
  for(let j=1;j<points.length;j++) {
    const [xa,ya]=points[j-1], [xb,yb]=points[j]
    const n=Math.ceil(Math.abs(xb-xa)/(height*.074))
    for (let i=0;i<n;i++) {
      const t=i/n, x=xa+(xb-xa)*t, y=ya+(yb-ya)*t
      const h=height*range(.3,1.2)*Math.pow(clamp((bottom-y)/height),.48)
      pine(x,y+.9,h,color)
      const depth=bottom-y+h*.85
      for(let d=0;d<depth;d+=range(.48,1.22)) {
        const xx=x+d*.065*noise(d)
        stroke(xx,bottom+d,range(4,11),range(.4,1.62),mirror,.46*(1-d/depth))
      }
    }
  }
  path('M'+xy(points[0][0],bottom-.12)+'H'+points.at(-1)[0]+'l-3 .36H'+points[0][0]+'Z','#ffdebf',.25)
}
shore([[-6,316],[54,320],[118,338],[148,336],[185,348],[234,353]],9,'#635e97','#74618c')
shore([[456,309],[400,317],[352,337],[310,346],[291,351]],11,'#645993','#75588e')
shore([[-5,285],[28,295],[72,330],[94,333],[125,350],[151,357],[176,363]],17,'#3b4a81','#39467b')
shore([[455,334],[424,340],[388,358],[353,365]],20,'#444a82','#534b82')
shore([[-5,311],[24,344],[59,366],[88,377],[118,382]],28,'#242f61','#26356d')
shore([[458,349],[444,362],[415,378],[374,387],[356,393]],22,'#28386b','#3e3b79')

// Tapered stands of pines and shrubs in the near field.
function bank(points,tall,fill,detail=false) {
  const line=contour(points,11,1.6)
  path('M'+join(line)+'V622H-5Z',fill)
  for(const [x,y] of line) {
    if(y-tall>625 || random()>.5) continue
    const h=tall*Math.pow(random(),1.8)*.6
    pine(x,y+3,h,fill,detail)
  }
}
bank([[-5,424],[28,446],[60,466],[92,515],[155,558],[177,600],[206,666],[297,675],[347,562],[404,523],[455,466]],87,'#293669')
for(const [x,y,h] of [[4,458,136],[19,463,111],[47,480,118],[58,480,84],[77,513,81],[103,531,65],[147,572,52],[397,539,92],[428,507,119],[446,484,141]]) {
  pine(x,y,h,'#293669',true)
}
bank([[-5,470],[36,506],[77,543],[135,561],[175,594],[225,625],[281,625],[340,576],[401,532],[455,509]],73,'#151f4b')
for(const [x,y,h] of [[5,531,198],[28,527,169],[45,545,115],[80,551,78],[104,571,114],[130,574,85],[160,605,66],[191,616,49],[351,589,74],[382,566,88],[405,559,130],[415,566,82],[449,548,166]]) {
  pine(x,y,h,'#161f4a',true)
}
bank([[-5,506],[61,550],[103,576],[152,598],[200,617],[291,626],[327,603],[389,573],[421,557],[455,532]],48,'#101735',true)

const layers = await raster().png().toBuffer()
const pixels = await sharp(water,{raw:{width,height,channels:3}})
  .composite([{input:layers}]).removeAlpha().raw().toBuffer()
for(let i=0;i<pixels.length;i+=3) {
  const grain=(random()+random()+random()-1.5)*6.8
  for(let c=0;c<3;c++) pixels[i+c]=Math.max(0,Math.min(255,pixels[i+c]+grain))
}
await sharp(pixels,{raw:{width,height,channels:3}}).jpeg({quality:94,chromaSubsampling:'4:4:4'})
  .toFile(fileURLToPath(new URL('../assets/landscape.jpg',import.meta.url)))
