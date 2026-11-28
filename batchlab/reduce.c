#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef struct { int *mood,*kind,*x,*y; } Columns;
enum { One, Calm, Distance, Weight };
static const int radius[]={-1,-1,-1,3,-1},power[]={6,1,1,2,9};
#define EXPRS \
 X(One,1) \
 X(Calm,columns.mood[row]!=0) \
 X(Distance,abs(columns.x[row]-16)+abs(columns.y[row]-16)) \
 X(Weight,value<=radius[columns.kind[row]]?power[columns.kind[row]]:0)
typedef int (*Kernel)(int,Columns,const char*,int,int);
#define SIGNATURE(name) __attribute__((noinline)) static int name(int count,Columns columns,const char *ops,int length,int mode)
SIGNATURE(rows){int sum=0;for(int row=0;row<count;row++){int value=0;for(int pc=0;pc<length;pc++)switch(ops[pc]){
#define X(op,expr) case op:value=(expr);break;
 EXPRS
#undef X
}sum+=value;}return sum;}
SIGNATURE(batch){int sum=0;for(int start=0;start<count;start+=256){int scratch[256];int end=start+256<count?start+256:count;
 for(int pc=0;pc<length;pc++)switch(ops[pc]){
#define X(op,expr) case op:for(int row=start;row<end;row++){int value=op==Weight?scratch[row-start]:0;scratch[row-start]=(expr);}break;
 EXPRS
#undef X
 }for(int lane=0;lane<end-start;lane++)sum+=scratch[lane];}return sum;}
SIGNATURE(native){int sum=0;if(mode==0)return count;if(mode==1){for(int row=0;row<count;row++)sum+=columns.mood[row]!=0;}else{for(int row=0;row<count;row++){int kind=columns.kind[row];if(abs(columns.x[row]-16)+abs(columns.y[row]-16)<=radius[kind])sum+=power[kind];}}return sum;}
static double now(void){struct timespec stamp;clock_gettime(CLOCK_MONOTONIC,&stamp);return stamp.tv_sec*1e9+stamp.tv_nsec;}
int main(int argc,char **argv){if(argc!=4)return 1;Kernel funcs[]={native,rows,batch};puts("query,rows,trial,native_ns,row_ns,batch_ns,sum");
 for(int count=100;count<=1000000;count*=10){int *data=malloc(count*16);Columns columns={data,data+count,data+count*2,data+count*3};for(int row=0;row<count;row++){columns.mood[row]=row%3;columns.kind[row]=row%5;columns.x[row]=12+row%9;columns.y[row]=13+row%7;}
 for(int mode=0;mode<3;mode++){char ops[2];int length=strlen(argv[mode+1]);if(length!=1+(mode==2))return 2;for(int pc=0;pc<length;pc++)ops[pc]=argv[mode+1][pc]-'0';int expected=native(count,columns,ops,length,mode);
 for(int trial=-1;trial<11;trial++){double times[3];for(int order=0;order<3;order++){int backend=(order+trial+1)%3,repeat=1+100000/count,result=0;double start=now();for(int iter=0;iter<repeat;iter++){__asm__ volatile("" ::: "memory");result=funcs[backend](count,columns,ops,length,mode);__asm__ volatile(""::"r"(result):"memory");}times[backend]=(now()-start)/repeat;if(result!=expected){fputs("归约结果不符\n",stderr);return 3;}}if(trial>=0)printf("%s,%d,%d,%.1f,%.1f,%.1f,%d\n",((const char*[]){"motes","calm","shelter"})[mode],count,trial,times[0],times[1],times[2],expected);}}
 free(data);}return 0;}
