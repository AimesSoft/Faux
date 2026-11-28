#define UNICODE
#define _UNICODE
#include <windows.h>
#include <evntrace.h>
#include <evntcons.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static ULONG pid,tid,active[256],width;
static ULONG64 counters[256][16],totals[16],slices,missing;
static void WINAPI consume(EVENT_RECORD *event){
    if(event->EventHeader.ProviderId.Data1!=0x3d6fa8d1)return;
    const unsigned code=event->EventHeader.EventDescriptor.Opcode;
    if(event->UserDataLength<8)return;
    ULONG ids[2];memcpy(ids,event->UserData,8);
    if(code==1 && ids[0]==pid && !tid){tid=ids[1];return;}
    if(code!=36 || !tid)return;
    unsigned cpu=event->BufferContext.ProcessorIndex;
    if(cpu>=256){fprintf(stderr,"处理器序号越界\n");exit(2);}
    if(ids[0]!=tid && ids[1]!=tid)return;
    for(unsigned index=0;index<event->ExtendedDataCount;++index){
        const EVENT_HEADER_EXTENDED_DATA_ITEM *item=&event->ExtendedData[index];
        if(item->ExtType!=EVENT_HEADER_EXT_TYPE_PMC_COUNTERS)continue;
        unsigned count=item->DataSize/8;
        if(!count || count>16 || (width && width!=count)){fprintf(stderr,"计数列数异常\n");exit(2);}
        width=count;ULONG64 *data=(ULONG64*)(ULONG_PTR)item->DataPtr;
        if(ids[1]==tid){if(active[cpu]){for(unsigned slot=0;slot<count;++slot){if(data[slot]<counters[cpu][slot]){fprintf(stderr,"计数倒退\n");exit(2);}totals[slot]+=data[slot]-counters[cpu][slot];}++slices;}else ++missing;active[cpu]=0;}
        if(ids[0]==tid){memcpy(counters[cpu],data,count*8);active[cpu]=1;}return;
    }
    ++missing;
}
int wmain(int argc,wchar_t **argv){
    if(argc!=3)return 2;pid=wcstoul(argv[2],NULL,10);EVENT_TRACE_LOGFILEW log={0};log.LogFileName=argv[1];log.ProcessTraceMode=PROCESS_TRACE_MODE_EVENT_RECORD;log.EventRecordCallback=consume;
    TRACEHANDLE file=OpenTraceW(&log);if(file==INVALID_PROCESSTRACE_HANDLE)return 2;
    ULONG error=ProcessTrace(&file,1,NULL,NULL);CloseTrace(file);
    printf("{\"tid\":%lu,\"slices\":%llu,\"missing\":%llu,\"lost\":%lu,\"counts\":[",tid,slices,missing,log.LogfileHeader.EventsLost);for(unsigned slot=0;slot<width;++slot)printf("%s%llu",slot?",":"",totals[slot]);puts("]}");
    return error||!slices||missing||log.LogfileHeader.EventsLost?2:0;
}
