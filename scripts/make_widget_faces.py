from pathlib import Path
from fontTools.ttLib import TTFont
from fontTools import subset
from fontTools.varLib.instancer import instantiateVariableFont
from sys import argv
root = Path(argv[1])
for name, weight, size in [('Plate Display',340,32), ('Plate Text',510,14)]:
    f = TTFont(root / 'Inter.ttf')
    s = subset.Subsetter()
    s.populate(unicodes=list(range(32,127))+[ord(c) for c in '°–−·…'])
    s.subset(f)
    instantiateVariableFont(f,{'wght':weight,'opsz':size},inplace=True)
    if 'STAT' in f: del f['STAT']
    names = f['name']
    for rec in list(names.names):
        if rec.nameID not in (0,5,8,9,11,13,14): names.names.remove(rec)
    ps=name.replace(' ','')+'-Regular'
    for id,v in [(1,name),(2,'Regular'),(3,ps+str(weight)),(4,name),(6,ps),(13,'Based on Inter. Licensed under the SIL Open Font License 1.1. See Inter-OFL.txt.')]:
        names.setName(v,id,3,1,0x409)
    f.save(root/(name.replace(' ','')+'.ttf'))
