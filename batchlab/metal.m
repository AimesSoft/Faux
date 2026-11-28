#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <time.h>

int main(int argc, char **argv) { @autoreleasepool {
    id<MTLDevice> device=MTLCreateSystemDefaultDevice(); NSError *error=nil;
    NSString *source=[NSString stringWithContentsOfFile:@(argv[1]) encoding:NSUTF8StringEncoding error:&error];
    id<MTLLibrary> library=[device newLibraryWithSource:source options:nil error:&error];
    if(!library){ NSLog(@"着色器编译失败：%@",error); return 1; }
    id<MTLCommandQueue> queue=[device newCommandQueue];
    printf("kernel,rows,trial,wall_ns,device_ns\n");
    for(NSString *name in @[@"mend",@"fix_add"]) {
        id<MTLComputePipelineState> pipeline=[device newComputePipelineStateWithFunction:[library newFunctionWithName:name] error:&error];
        BOOL fixed=[name isEqualToString:@"fix_add"];
        for(unsigned count=1;count<=1000000;count=count==1?100:count*10) { @autoreleasepool {
            unsigned stride=fixed?8:4;
            id<MTLBuffer> values=[device newBufferWithLength:count*stride options:MTLResourceStorageModeShared];
            id<MTLBuffer> limits=[device newBufferWithLength:count*stride options:MTLResourceStorageModeShared];
            id<MTLBuffer> output=[device newBufferWithLength:count*2*stride options:MTLResourceStorageModeShared];
            for(unsigned row=0;row<count;row++) {
                if(fixed) { ((int64_t*)values.contents)[row]=row%4==0?INT64_MAX:(int64_t)row*4294967295; ((int64_t*)limits.contents)[row]=1; }
                else { ((int*)values.contents)[row]=(int)(row%113)-50; ((int*)limits.contents)[row]=(int)(row%73)-25; }
            }
            for(int trial=-1;trial<11;trial++){ @autoreleasepool {
                uint64_t start=clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
                id<MTLCommandBuffer> command=[queue commandBuffer]; id<MTLComputeCommandEncoder> encoder=[command computeCommandEncoder];
                [encoder setComputePipelineState:pipeline]; [encoder setBuffer:values offset:0 atIndex:0]; [encoder setBuffer:limits offset:0 atIndex:1]; [encoder setBuffer:output offset:0 atIndex:2];
                [encoder dispatchThreads:MTLSizeMake(count,1,1) threadsPerThreadgroup:MTLSizeMake(64,1,1)]; [encoder endEncoding]; [command commit]; [command waitUntilCompleted];
                uint64_t elapsed=clock_gettime_nsec_np(CLOCK_UPTIME_RAW)-start;
                if(command.error){NSLog(@"派发失败：%@",command.error);return 2;}
                if(trial>=0) printf("%s,%u,%d,%llu,%.1f\n",name.UTF8String,count,trial,elapsed,(command.GPUEndTime-command.GPUStartTime)*1e9);
            }}
            for(unsigned row=0;row<count;row++) {
                if(fixed){int64_t expected; BOOL failed=__builtin_add_overflow(((int64_t*)values.contents)[row],((int64_t*)limits.contents)[row],&expected); int64_t *pair=(int64_t*)output.contents+row*2; if(pair[0]!=expected||pair[1]!=failed)return 3;}
                else {int next=((int*)values.contents)[row]+1,limit=((int*)limits.contents)[row],*pair=(int*)output.contents+row*2;if(pair[0]!=MIN(next,limit)||pair[1])return 4;}
            }
        }}
    }
    return 0;
}}
