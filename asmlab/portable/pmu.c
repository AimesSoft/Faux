#include <dlfcn.h>
#include <errno.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define API(result,name,...) static result (*name)(__VA_ARGS__)
API(int,kpep_db_create,const char *,void **);
API(int,kpep_db_event,void *,const char *,void **);
API(int,kpep_config_create,void *,void **);
API(int,kpep_config_force_counters,void *);
API(int,kpep_config_add_event,void *,void **,unsigned,unsigned *);
API(int,kpep_config_kpc,void *,uint64_t *,size_t);
API(int,kpep_config_kpc_classes,void *,unsigned *);
API(int,kpep_config_kpc_count,void *,size_t *);
API(int,kpep_config_kpc_map,void *,size_t *,size_t);
API(int,kpc_force_all_ctrs_get,int *);
API(int,kpc_force_all_ctrs_set,int);
API(unsigned,kpc_get_counting,void);
API(unsigned,kpc_get_thread_counting,void);
API(unsigned,kpc_get_counter_count,unsigned);
API(unsigned,kpc_get_config_count,unsigned);
API(int,kpc_set_counting,unsigned);
API(int,kpc_set_thread_counting,unsigned);
API(int,kpc_set_config,unsigned,uint64_t *);
API(int,kpc_get_config,unsigned,uint64_t *);
API(int,kpc_get_thread_counters,unsigned,unsigned,uint64_t *);

static const char *groups[][5]={{"INST_ALL","CORE_ACTIVE_CYCLE","RETIRE_UOP","BRANCH_INDIR_MISPRED_NONSPEC","BRANCH_COND_MISPRED_NONSPEC"},{"INST_ALL","CORE_ACTIVE_CYCLE","L1D_CACHE_MISS_LD_NONSPEC","L1I_CACHE_MISS_DEMAND",NULL}};
static size_t mapping[32]; static uint64_t before[32],saved[32];
static unsigned group,classes,original_count,original_thread,slots;
static int acquired,configured,active; static sigset_t previous;
static void restore(void){
    if(!acquired)return;
    int failed=kpc_set_thread_counting(original_thread);
    failed|=kpc_set_counting(original_count);
    if(configured)failed|=kpc_set_config(classes,saved);
    failed|=kpc_force_all_ctrs_set(0); acquired=0;
    if(failed){fputs("无法恢复 PMU 配置，请检查是否有其他采集会话\n",stderr);_Exit(2);}
}
static void die(const char *step,int code){fprintf(stderr,"PMU 失败：%s，返回 %d，errno %d\n",step,code,errno);exit(2);}
#define CHECK(call) do{int status=(call);if(status)die(#call,status);}while(0)
#define LOAD(handle,name) do{name=dlsym(handle,#name);if(!name)die(#name,-1);}while(0)
void lab_pmu_begin(size_t count){
    const char *setting=getenv("ASMLAB_PMU_GROUP"); if(!setting||count==17)return;
    if(geteuid()!=0){fputs("读取原始 PMU 事件需要 root；未启用替代计数器\n",stderr);exit(2);}
    if(strcmp(setting,"0")&&strcmp(setting,"1"))die("未知事件组",-1);
    group=setting[0]-'0';
    void *perf=dlopen("/System/Library/PrivateFrameworks/kperf.framework/kperf",RTLD_NOW);
    void *data=dlopen("/System/Library/PrivateFrameworks/kperfdata.framework/kperfdata",RTLD_NOW);
    if(!perf||!data)die("无法载入私有框架",-1);
    LOAD(data,kpep_db_create);LOAD(data,kpep_db_event);LOAD(data,kpep_config_create);LOAD(data,kpep_config_force_counters);LOAD(data,kpep_config_add_event);LOAD(data,kpep_config_kpc_classes);LOAD(data,kpep_config_kpc_count);LOAD(data,kpep_config_kpc);LOAD(data,kpep_config_kpc_map);
    LOAD(perf,kpc_force_all_ctrs_get);LOAD(perf,kpc_force_all_ctrs_set);LOAD(perf,kpc_get_counting);LOAD(perf,kpc_get_thread_counting);LOAD(perf,kpc_get_counter_count);LOAD(perf,kpc_get_config_count);LOAD(perf,kpc_set_counting);LOAD(perf,kpc_set_thread_counting);LOAD(perf,kpc_get_config);LOAD(perf,kpc_set_config);LOAD(perf,kpc_get_thread_counters);
    void *db,*cfg; CHECK(kpep_db_create(NULL,&db));CHECK(kpep_config_create(db,&cfg));CHECK(kpep_config_force_counters(cfg));
    for(unsigned index=0;index<5&&groups[group][index];index++){
        void *event;int status=kpep_db_event(db,groups[group][index],&event); if(status)die(groups[group][index],status);
        CHECK(kpep_config_add_event(cfg,&event,1,NULL));
    }
    uint64_t config[32];size_t config_count; int forced;
    CHECK(kpep_config_kpc_classes(cfg,&classes));CHECK(kpep_config_kpc_count(cfg,&config_count));
    if(!config_count||config_count>32)die("配置寄存器数量不符",-1);
    CHECK(kpep_config_kpc_map(cfg,mapping,sizeof(mapping)));CHECK(kpep_config_kpc(cfg,config,sizeof(config)));
    CHECK(kpc_force_all_ctrs_get(&forced));original_count=kpc_get_counting();original_thread=kpc_get_thread_counting();
    if(forced||((original_count|original_thread)&~1u))die("计数器已被占用，不覆盖现有会话",-1);
    sigset_t mask;sigemptyset(&mask);sigaddset(&mask,SIGINT);sigaddset(&mask,SIGTERM);sigaddset(&mask,SIGHUP);CHECK(sigprocmask(SIG_BLOCK,&mask,&previous));
    if(atexit(restore))die("无法登记恢复操作",-1);
    CHECK(kpc_force_all_ctrs_set(1));acquired=1;
    if(kpc_get_config_count(classes)!=config_count)die("内核与事件表的寄存器数不符",-1);
    CHECK(kpc_get_config(classes,saved));configured=1;CHECK(kpc_set_config(classes,config));
    CHECK(kpc_set_counting(classes));CHECK(kpc_set_thread_counting(classes));slots=kpc_get_counter_count(classes);
    if(!slots||slots>32)die("无效的线程计数器数量",-1);
    for(unsigned index=0;index<5&&groups[group][index];index++)if(mapping[index]>=slots)die("事件映射越界",-1);
    active=1;CHECK(kpc_get_thread_counters(0,slots,before));
}
void lab_pmu_end(void){
    if(!active)return;
    uint64_t after[32]; CHECK(kpc_get_thread_counters(0,slots,after));restore();active=0;CHECK(sigprocmask(SIG_SETMASK,&previous,NULL));
    fprintf(stderr,"PMU {");for(unsigned index=0;index<5&&groups[group][index];index++){
        size_t slot=mapping[index];if(after[slot]<before[slot])die("计数倒退",-1);
        fprintf(stderr,"%s\"%s\":%llu",index?",":"",groups[group][index],(unsigned long long)(after[slot]-before[slot]));
    }fprintf(stderr,"}\n");
}
