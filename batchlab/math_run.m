#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
int main(int argc,char **argv){@autoreleasepool{
    NSData *input=[[NSFileHandle fileHandleWithStandardInput] readDataToEndOfFile];id<MTLDevice> device=MTLCreateSystemDefaultDevice();NSError *error=nil;
    NSString *source=[NSString stringWithContentsOfFile:@(argv[1]) encoding:NSUTF8StringEncoding error:&error];id<MTLLibrary> library=[device newLibraryWithSource:source options:nil error:&error];if(!library){NSLog(@"着色器编译失败：%@",error);return 1;}
    NSUInteger count=input.length/(argc==2?16:strtoul(argv[2],NULL,10));NSUInteger size=count*(argc==2?80:8);
    id<MTLComputePipelineState> pipeline=[device newComputePipelineStateWithFunction:[library newFunctionWithName:@"calculate"] error:&error];id<MTLCommandQueue> queue=[device newCommandQueue];id<MTLCommandBuffer> command=[queue commandBuffer];id<MTLComputeCommandEncoder> encoder=[command computeCommandEncoder];id<MTLBuffer> pairs=[device newBufferWithBytes:input.bytes length:input.length options:MTLResourceStorageModeShared],output=[device newBufferWithLength:size options:MTLResourceStorageModeShared];[encoder setComputePipelineState:pipeline];[encoder setBuffer:pairs offset:0 atIndex:0];[encoder setBuffer:output offset:0 atIndex:1];[encoder dispatchThreads:MTLSizeMake(count,1,1) threadsPerThreadgroup:MTLSizeMake(64,1,1)];[encoder endEncoding];[command commit];[command waitUntilCompleted];if(command.error){NSLog(@"计算内核失败：%@",command.error);return 2;}fwrite(output.contents,1,output.length,stdout);return 0;
}}
