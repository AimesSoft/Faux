if (frame[7]==1 && frame[1]<frame[2] && frame[2]<=1009 && ctx->length>=2 &&
    ctx->block[0]<1009 && ctx->block[1]<1009 && budget>=frame[2]-frame[1]) {
    unsigned index=frame[1],limit=frame[2],first=ctx->block[0],second=ctx->block[1],temp;
    budget-=limit-index;
    PLATFORM_LOOP
    ctx->block[0]=first; ctx->block[1]=second;
    frame[0]=0; frame[1]=limit; frame[3]=0; frame[4]=1; frame[5]=first; frame[6]=second;
    const u8 *next=pc+4; JUMP(table[*next]);
}
GENERATED_BODY
