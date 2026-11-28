#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <time.h>
int main(int argc,char **argv){@autoreleasepool{
    id<MTLDevice> device=MTLCreateSystemDefaultDevice();id<MTLCommandQueue> queue=[device newCommandQueue];NSError *error=nil;
    NSString *source=[NSString stringWithContentsOfFile:@(argv[1]) encoding:NSUTF8StringEncoding error:&error];puts("query,rows,trial,wall_ns,device_ns,sum");
    for(int mode=0;mode<3;mode++){
        MTLCompileOptions *options=[MTLCompileOptions new];options.preprocessorMacros=@{@"MODE":@(mode)};
        id<MTLLibrary> library=[device newLibraryWithSource:source options:options error:&error];if(!library){NSLog(@"着色器编译失败：%@",error);return 1;}
        id<MTLComputePipelineState> pipeline=[device newComputePipelineStateWithFunction:[library newFunctionWithName:@"reduce_query"] error:&error];
        for(int count=1;count<=1000000;count=count==1?100:count*10){@autoreleasepool{
            int width=((int[]){0,1,3})[mode];id<MTLBuffer> inputs=[device newBufferWithLength:4*(1+width*count) options:MTLResourceStorageModeShared],output=[device newBufferWithLength:4 options:MTLResourceStorageModeShared];
            int *data=inputs.contents;*data=count;int expected=0;for(int row=0;row<count;row++){if(mode==0){expected++;continue;}if(mode==1){data[1+row]=row%3;expected+=row%3!=0;continue;}data[1+row]=row%5;data[1+row+count]=12+row%9;data[1+row+count*2]=13+row%7;expected+=2*(row%5==3&&abs(row%9-4)+abs(row%7-3)<=3);}
            for(int trial=-1;trial<11;trial++){@autoreleasepool{uint64_t start=clock_gettime_nsec_np(CLOCK_UPTIME_RAW);id<MTLCommandBuffer> command=[queue commandBuffer];id<MTLBlitCommandEncoder> clear=[command blitCommandEncoder];[clear fillBuffer:output range:NSMakeRange(0,4) value:0];[clear endEncoding];id<MTLComputeCommandEncoder> encoder=[command computeCommandEncoder];[encoder setComputePipelineState:pipeline];[encoder setBuffer:inputs offset:0 atIndex:0];[encoder setBuffer:output offset:0 atIndex:1];[encoder dispatchThreadgroups:MTLSizeMake((count+63)/64,1,1) threadsPerThreadgroup:MTLSizeMake(64,1,1)];[encoder endEncoding];[command commit];[command waitUntilCompleted];uint64_t elapsed=clock_gettime_nsec_np(CLOCK_UPTIME_RAW)-start;
                if(command.error||*(int*)output.contents!=expected){NSLog(@"归约失败：%@",command.error);return 2;}if(trial>=0)printf("%s,%d,%d,%llu,%.1f,%d\n",((char*[]){"motes","calm","shelter"})[mode],count,trial,elapsed,(command.GPUEndTime-command.GPUStartTime)*1e9,expected);
            }}
        }}
    }return 0;
}}
