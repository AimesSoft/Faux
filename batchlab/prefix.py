"""检查带溢出的加法归约：总和不足以决定是否重放，须保存前缀极值。"""
from itertools import product
import json

minimum,maximum=-(1<<31),(1<<31)-1
def combine(left,right):
    total,low,high=left;other,least,greatest=right
    return total+other,min(low,total+least),max(high,total+greatest)

def reduce_tree(values):
    nodes=[(value,min(0,value),max(0,value)) for value in values]
    while len(nodes)>1:
        nodes=[combine(nodes[index],nodes[index+1]) if index+1<len(nodes) else nodes[index] for index in range(0,len(nodes),2)]
    return nodes[0]

matched=0
for length in range(1,6):
    for values in product((minimum,-1,0,1,maximum),repeat=length):
        total,low,high=reduce_tree(values)
        for initial in (minimum,0,maximum):
            current=initial;failed=False
            for value in values:
                current+=value
                if not minimum<=current<=maximum:failed=True;break
            replay=initial+low<minimum or initial+high>maximum
            assert replay==failed and (failed or current==initial+total),'归约前缀证明错误'
            matched+=1
print(json.dumps(dict(matched=matched)))
